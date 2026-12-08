# ADR 0009 : Persistance SQLite dans une crate dédiée `om-repo`

- **Statut :** Proposé
- **Date :** 2026-12-08
- **Références :** `ARCHITECTURE.md` §1 (C5, C6, C7), §2 (découpage du dépôt), §3 (ports), §9 (démarrage garanti), §10 (modèle de données) ; [ADR-0001](0001-tauri-et-crates.md) (tableau des crates) ; [ADR-0003](0003-injection-de-dependances.md) ; [ADR-0008](0008-configuration-a-chaud-et-invariants.md) ; issue #37

## Contexte

Les services dépendent de ports, jamais d'implémentations concrètes (§3, ADR-0003). L'issue #37 demande six repositories : `MediaRepository`, `SourceRepository`, `ProgressRepository`, `DeviceRepository`, `ExtensionRepository` et `SettingsRepository`. Chacun a une implémentation `sqlx`, et un faux sur lequel passent les mêmes tests.

Jusqu'ici, `infra` contenait l'ouverture de la base, les migrations et `SqliteSettingsRepository`, à côté du trousseau, de l'horloge et, bientôt, des clients SMB, TMDB et MusicBrainz (ADR-0001). Avec six repositories, SQLite deviendrait la plus grosse partie d'`infra` et lierait la compilation des clients réseau à celle de `sqlx`.

Contraintes appliquées :

- **C5** : `core` reste sans `sqlx`. Les tests de scan, de reprise et d'expiration tournent sur des faux en mémoire, sans base.
- **C6** : la suppression se fait en deux temps (`missing_since`, puis purge). Un repository ne déduit jamais une suppression d'un listage.
- **§9** : l'application démarre même si le fichier de base est inaccessible.

Deux règles de §3 se contredisaient. Le tableau des ports donne « SQLite `:memory:` » comme faux des repositories. `.claude/rules/rust.md` demande un faux en mémoire dans `testing.rs` pour chaque port. Cet ADR tranche.

## Décision

### Crate

- La crate `crates/repo` (package `om-repo`) contient toute la persistance SQLite : `db.rs` (pool, WAL, clés étrangères, `sqlx::migrate!`), `migrations/` et un module par repository (`SqliteSettingsRepository`, `SqliteSourceRepository`, `SqliteMediaRepository`, `SqliteProgressRepository`, `SqliteDeviceRepository`, `SqliteExtensionRepository`).
- `infra` ne dépend plus de `sqlx`. Elle garde l'horloge système, l'environnement, le trousseau et, plus tard, SMB, TMDB et MusicBrainz.
- Sens des dépendances : `src-tauri → {infra, om-repo, player-mpv, remote-api} → core`.
- Cette décision remplace le tableau des crates d'ADR-0001 sur ce seul point (SQLite quitte `infra`). Le statut d'ADR-0001 le signale ; le reste d'ADR-0001 est inchangé.

### Ports et conventions

- Les traits et leurs types vivent dans `om_core::repository`. `SettingsRepository` reste dans `om_core::settings`.
- L'appelant fournit les identifiants. Le repository horodate les lignes avec le port `Clock` qu'il reçoit dans `new()` (en millisecondes Unix).
- Erreurs : un `AppError` avec le code `storage`, `not_found` ou `conflict` (constantes `om_core::repository::{STORAGE, NOT_FOUND, CONFLICT}`). Les violations d'unicité et de clé étrangère sont traduites en `conflict` et `not_found`.
- La surface couvre les besoins de l'EPIC 05 plus un CRUD minimal. Les listings paginés et la recherche FTS5 de l'EPIC 08 seront ajoutés avec leurs services.
- La suppression en deux temps (C6) apparaît dans le port : `mark_missing(source, génération)` puis `purge_missing(seuil)`. `upsert_files` remet `missing_since` à `NULL` et conserve l'identifiant et le lien vers l'œuvre d'un chemin déjà connu.

### Faux et suite de contrat

- `om_core::testing::MemoryRepositories` construit les six repositories sur un état partagé. Les cascades se comportent donc comme les clés étrangères SQLite : supprimer une source supprime ses fichiers, désinstaller une extension supprime ses sources. Une écriture qui échoue ne laisse rien. `set_fail_writes` simule une panne de stockage.
- `om_core::testing::contract` définit le comportement attendu. La macro `repository_contract_tests!(factory)` génère un `#[tokio::test]` par cas. Elle est appelée dans `crates/core/tests/repository_contract.rs` (faux) et dans `crates/repo/tests/contract.rs` (SQLite `:memory:`). Le critère de l'issue « les mêmes tests passent sur le réel et le faux » est donc vérifié par le compilateur et par `cargo test`.

### Requêtes

- Requêtes `sqlx::query` exécutées à l'exécution, sans les macros `query!`. sqlx 0.9 n'accepte que des `&'static str` : les listes de colonnes partagées sont des `macro_rules!` assemblées par `concat!`, jamais par `format!`.

### Démarrage

- `bootstrap.rs` ouvre la base une seule fois avec `om_repo::open(path, clock)`, qui renvoie un `om_core::Repositories` (un `Arc<dyn …>` par repository, même pool).
- Si le fichier est inaccessible, tous les repositories passent sur `om_repo::open_in_memory`, avec l'avertissement `storage` « Base de données inaccessible : <cause>. Les modifications ne seront pas conservées. » Ce repli étend à toute la base celui qu'ADR-0008 définissait pour les réglages.
- Le pool `:memory:` garde une seule connexion, sans délai d'inactivité ni durée de vie maximale. sqlx ouvre `sqlite::memory:` comme une base en cache partagé, que SQLite libère avec sa dernière connexion : avec les délais par défaut de sqlx (10 et 30 minutes), le repli perdrait son schéma en cours de session.
- Une transaction qui lit avant d'écrire s'ouvre en `BEGIN IMMEDIATE` (`upsert_files`). En WAL, une transaction différée qui passe de la lecture à l'écriture échoue aussitôt (`SQLITE_BUSY`, sans attente) si une autre connexion a validé entre-temps. `crates/repo/tests/concurrency.rs` le vérifie avec des scans parallèles sur une base fichier.

## Alternatives écartées

- **Garder SQLite dans `infra`** : c'est le découpage d'ADR-0001. Écarté, car `infra` mélangerait persistance et clients réseau, et chaque modification de schéma recompilerait SMB et TMDB.
- **Une crate par repository** : rien ne le justifie. Les repositories partagent le pool, les migrations et les cascades.
- **SQLite `:memory:` comme seul faux** : moins de code. Écarté, car les tests des services de `core` devraient alors dépendre d'`om-repo`, et les pannes programmables (§3, `rust.md`) seraient difficiles à simuler.
- **Macros `query!` vérifiées à la compilation** : écartées, car elles demandent un cache `.sqlx/` commité et à jour, `sqlx-cli` en local et une vérification en CI. La suite de contrat sur `:memory:` détecte les mêmes erreurs SQL dans `cargo test`.
- **Identifiants générés par le repository (UUID v7)** : écarté, car cela ajoute une dépendance et rend les tests moins déterministes. Le générateur sera ajouté par le premier service qui en a besoin.
- **Arrêt bloquant si la base est inaccessible** : écarté, car cela contredit §9 (l'application doit démarrer).

## Conséquences

### Positives

- Un seul endroit possède le schéma et son accès. `infra` n'a plus de dépendance à `sqlx`.
- Faux et SQLite ne peuvent pas diverger sans qu'un test du contrat échoue.
- Les services de l'EPIC 05 (registre, scan) reçoivent des ports déjà testés.

### Négatives et compromis

- Un nouveau cas de contrat doit être ajouté à la fonction et à la liste de la macro, sinon il ne s'exécute pas. Seule la revue peut le vérifier.
- Le faux copie l'état à chaque écriture pour imiter une transaction. C'est acceptable pour des tests, pas pour une utilisation réelle.
- Les erreurs SQL apparaissent à l'exécution des tests, pas à la compilation.

### Risques et suivi

- `ARCHITECTURE.md` §2 et §3 et `AGENTS.md` sont mis à jour dans la même PR (#37).
- ADR-0008 (encore « Proposé ») est mis à jour : chemins sous `crates/repo/` et texte de l'avertissement de repli.
- La purge des œuvres orphelines après `purge_missing` n'est pas décidée ici : elle relève du scan (#41).
