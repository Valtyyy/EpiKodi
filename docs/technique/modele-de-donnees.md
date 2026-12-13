# Modèle de données

Dictionnaire des champs de la base SQLite. Vue d'ensemble et diagramme : [ARCHITECTURE.md §10](../../ARCHITECTURE.md#10-modèle-de-données). Source de vérité : les migrations de `crates/repo/migrations/`.

## Ouverture et migrations

- `om_repo::db::open` ouvre le fichier `open-mosaik.db` en mode **WAL**, avec les clés étrangères actives, puis applique les migrations en attente (`sqlx::migrate!`).
- Chaque migration est versionnée par son préfixe (`0001_`, `0002_`…). `sqlx` enregistre les versions appliquées et leur somme de contrôle dans `_sqlx_migrations`, et exécute chaque migration dans une transaction.
- **Une migration fusionnée n'est jamais modifiée** : sa somme de contrôle changerait et l'ouverture des bases existantes échouerait. Toute évolution passe par une nouvelle migration.
- **Les scripts sont idempotents** : chaque `CREATE` porte `IF NOT EXISTS`. Rejouer un script sur une base déjà à jour ne change rien et ne perd aucune donnée (test `migration_scripts_are_idempotent`).

| Migration | Contenu |
|---|---|
| `0001_setting.sql` | Réglages (§9) |
| `0002_library.sql` | Extensions, sources, fichiers, œuvres, progression |
| `0003_enrichment.sql` | Candidats, file d'enrichissement, images, casting, genres |
| `0004_paired_device.sql` | Téléphones appairés |
| `0005_media_fts.sql` | Recherche plein texte `media_fts` |
| `0006_audio_tags.sql` | Tags audio lus par le scan |
| `0007_match_key.sql` | Clés de reconnaissance (dédoublonnage des œuvres au rescan) |

## Conventions

- Tables `STRICT` : SQLite refuse une valeur du mauvais type au lieu de la convertir en silence.
- Identifiants `TEXT`, générés par l'application. Exception : `genre.id`, entier, table de référence interne.
- Dates : `INTEGER`, millisecondes Unix, fournies par le port `Clock` (`now_ms`).
- Booléens : `INTEGER` contraint à `0` ou `1`.
- Énumérations : `TEXT` avec une contrainte `CHECK (... IN (...))`, alignée sur l'enum Rust correspondante.
- Propriétaire multiple (`artwork`, `credit`, `genre_link`) : plusieurs clés étrangères facultatives et une contrainte « exactement une renseignée ». La suppression en cascade reste ainsi assurée par SQLite.
- **Fichier et œuvre sont séparés.** Supprimer une œuvre (`media_item`) remet `media_file.media_item_id` à `NULL` sans supprimer le fichier. Supprimer une source supprime ses fichiers.

## Sources et fichiers

### `extension`

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `id` | TEXT | PK | Identifiant du manifeste (`org.example.films`) |
| `name` | TEXT | non nul | Nom affiché |
| `version` | TEXT | non nul | Version installée |
| `enabled` | INTEGER | 0/1, défaut 0 | Activée par l'utilisateur |
| `granted_permissions` | TEXT | JSON valide, défaut `{}` | Permissions accordées au consentement |
| `status` | TEXT | `validated`, `enabled`, `running`, `disabled`, `crashed`, `faulted` | Dernier état connu du cycle de vie (§7) |
| `installed_at` | INTEGER | non nul | Date d'installation |
| `updated_at` | INTEGER | non nul | Dernière modification |

### `source`

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `id` | TEXT | PK | |
| `kind` | TEXT | `local`, `smb`, `extension` | Type de fournisseur |
| `name` | TEXT | non nul | Nom affiché |
| `location` | TEXT | non nul | Chemin local, URL `smb://[domaine;]utilisateur@hôte[:port]/partage[/dossier…]` (sans mot de passe, ADR-0010) ou identifiant de source d'extension |
| `credential_ref` | TEXT | nullable | Référence `[a-z0-9:_-]` vers le Secret Service (`CredentialStore`), **jamais le secret** (C7) |
| `extension_id` | TEXT | FK `extension`, cascade | Renseigné si et seulement si `kind = 'extension'` |
| `current_generation` | INTEGER | ≥ 0, défaut 0 | Génération du dernier scan complet |
| `created_at` | INTEGER | non nul | Date d'ajout |
| `last_scan_at` | INTEGER | nullable | Fin du dernier scan complet |

L'état de santé (`Online`, `Slow`, `Unreachable`) n'est pas stocké : il est recalculé à l'exécution.

### `media_file`

Ce qui existe sur une source.

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `id` | TEXT | PK | |
| `source_id` | TEXT | FK `source`, cascade | Source qui contient le fichier |
| `media_item_id` | TEXT | FK `media_item`, `SET NULL` | Œuvre reconnue, `NULL` si aucune |
| `rel_path` | TEXT | unique par source | Chemin relatif à la racine de la source |
| `size` | INTEGER | ≥ 0 | Taille en octets |
| `mtime` | INTEGER | non nul | Date de modification (ms) |
| `generation` | INTEGER | ≥ 0 | Dernier scan qui a vu le fichier |
| `missing_since` | INTEGER | nullable | `NULL` si présent ; sinon date de la première absence constatée, avant purge différée |

Index : `(source_id, generation)` pour détecter les absents, `missing_since` partiel pour la purge.

### `audio_tags`

Tags d'un fichier audio lus par le scan (#42), complétés par ses dossiers `Artiste/Album/`. Ils servent d'entrée à la reconnaissance des pistes (EPIC 06). Une ligne décrit le fichier à la taille et à la date de sa ligne `media_file` : un scan qui voit le fichier changé sans le relire efface la ligne, et le scan suivant le relit.

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `file_id` | TEXT | PK, FK `media_file`, cascade | Fichier décrit |
| `title`, `artist`, `album_artist`, `album` | TEXT | nullable | Textes des tags, ou des dossiers à défaut |
| `track`, `disc` | INTEGER | ≥ 1, nullable | Numéros de piste et de disque |
| `duration_ms` | INTEGER | ≥ 0, nullable | Durée lue dans le fichier |

## Œuvres

### `media_item`

Ce qui est reconnu, quel que soit le type.

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `id` | TEXT | PK | |
| `kind` | TEXT | `movie`, `episode`, `track` | Table de détail associée |
| `title` | TEXT | non nul | Titre affiché, indexé dans `media_fts` |
| `sort_title` | TEXT | non nul | Clé de tri (sans article, normalisée) |
| `duration_ms` | INTEGER | ≥ 0, nullable | Durée |
| `match_locked` | INTEGER | 0/1 | Correction manuelle : un nouveau scan ne l'écrase pas |
| `match_confidence` | REAL | 0 à 1, nullable | Score de reconnaissance ; sous le seuil, « à vérifier » |
| `favorite` | INTEGER | 0/1 | Favori |
| `watched` | INTEGER | 0/1 | Vu ou écouté |
| `added_at` | INTEGER | non nul | Date d'ajout |
| `updated_at` | INTEGER | non nul | Dernière modification |

### `movie`

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `media_item_id` | TEXT | PK, FK `media_item`, cascade | |
| `year` | INTEGER | nullable | Année de sortie |
| `original_title` | TEXT | nullable | Titre original |
| `overview` | TEXT | nullable | Résumé |
| `tmdb_id` | INTEGER | nullable | Identifiant TMDB |

### `series`, `season`, `episode`

| Table | Champ | Type | Contrainte | Rôle |
|---|---|---|---|---|
| `series` | `id` | TEXT | PK | |
| | `title`, `sort_title` | TEXT | non nul | Titre et clé de tri |
| | `year` | INTEGER | nullable | Première diffusion |
| | `overview` | TEXT | nullable | Résumé |
| | `tmdb_id` | INTEGER | unique si renseigné | Identifiant TMDB |
| `season` | `id` | TEXT | PK | |
| | `series_id` | TEXT | FK `series`, cascade | |
| | `number` | INTEGER | ≥ 0, unique par série | 0 pour les épisodes spéciaux |
| | `title` | TEXT | nullable | |
| `episode` | `media_item_id` | TEXT | PK, FK `media_item`, cascade | |
| | `season_id` | TEXT | FK `season`, cascade | |
| | `number` | INTEGER | ≥ 0 | Numéro dans la saison |
| | `overview` | TEXT | nullable | |
| | `air_date` | TEXT | nullable | Date de diffusion, `AAAA-MM-JJ` |

### `artist`, `album`, `track`

| Table | Champ | Type | Contrainte | Rôle |
|---|---|---|---|---|
| `artist` | `id` | TEXT | PK | |
| | `name`, `sort_name` | TEXT | non nul | Nom et clé de tri |
| | `musicbrainz_id` | TEXT | unique si renseigné | MBID |
| `album` | `id` | TEXT | PK | |
| | `artist_id` | TEXT | FK `artist`, `SET NULL` | `NULL` pour une compilation |
| | `title`, `sort_title` | TEXT | non nul | |
| | `year` | INTEGER | nullable | |
| | `musicbrainz_id` | TEXT | unique si renseigné | MBID de la *release* |
| `track` | `media_item_id` | TEXT | PK, FK `media_item`, cascade | |
| | `album_id` | TEXT | FK `album`, `SET NULL` | |
| | `artist_id` | TEXT | FK `artist`, `SET NULL` | Artiste du morceau, parfois différent de celui de l'album |
| | `disc` | INTEGER | ≥ 1, nullable | Numéro de disque |
| | `number` | INTEGER | ≥ 0, nullable | Numéro de piste |
| | `musicbrainz_id` | TEXT | nullable | MBID de l'enregistrement |

### `playback_progress`

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `media_item_id` | TEXT | PK, FK `media_item`, cascade | |
| `position_ms` | INTEGER | ≥ 0 | Position de reprise |
| `updated_at` | INTEGER | non nul | Dernière sauvegarde |

## Enrichissement

### `match_candidate`

Candidats conservés pour la correction manuelle, qui ne relance aucune requête.

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `id` | TEXT | PK | |
| `media_item_id` | TEXT | FK `media_item`, cascade | Œuvre concernée |
| `provider` | TEXT | `tmdb`, `musicbrainz`, `extension` | Fournisseur |
| `external_id` | TEXT | unique par œuvre et fournisseur | Identifiant chez le fournisseur |
| `title` | TEXT | non nul | Titre proposé |
| `year` | INTEGER | nullable | Année proposée |
| `score` | REAL | 0 à 1 | Score de classement |
| `payload` | TEXT | JSON valide | Détails nécessaires pour appliquer le candidat |
| `created_at` | INTEGER | non nul | |

### `enrichment_job`

File persistante : elle survit à un redémarrage et reprend au retour du réseau.

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `id` | TEXT | PK | |
| `media_item_id` | TEXT | FK `media_item`, cascade | |
| `provider` | TEXT | `tmdb`, `musicbrainz` ; unique par œuvre | |
| `status` | TEXT | `pending`, `running`, `done`, `failed` | |
| `attempts` | INTEGER | ≥ 0 | Essais effectués |
| `next_attempt_at` | INTEGER | non nul | Prochain essai (délai croissant) |
| `last_error` | TEXT | nullable | Dernier code d'erreur (`metadata_unreachable`…), sans secret |
| `created_at`, `updated_at` | INTEGER | non nul | |

Index `(status, next_attempt_at)` : sélection des tâches dues.

- Identifiant : `job:<media_item_id>:<provider>`. La tâche est créée avec son œuvre, dans la même transaction.
- **En attente** (`parked`) : `pending` avec `next_attempt_at` = 2^63 − 1 (`om_core::PARKED_AT_MS`). Une tâche TMDB y passe sans clé ou avec une clé refusée, sans compter d'essai ; elle en sort quand une clé est enregistrée ou au démarrage.
- `attempts` compte les essais qui ont atteint le fournisseur. Les délais et la reprise sont décrits dans [ARCHITECTURE.md §4](../../ARCHITECTURE.md#enrichissement-et-cache).

### `match_key`

Clés de reconnaissance : un rescan retrouve une œuvre, une série, un artiste ou un album par ce que la reconnaissance a lu, pas par son titre affiché, que l'enrichissement réécrit.

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `key` | TEXT | PK | Clé préfixée par son type : `movie:alien:1979`, `series:doctor who:2005`, `episode:<clé série>:1:2`, `artist:daft punk`, `album:<clé artiste>:discovery`, `track:<clé album>:1:3:digital love` |
| `media_item_id`, `series_id`, `artist_id`, `album_id` | TEXT | FK, cascade ; exactement une renseignée | Ligne désignée |

- Normalisation (`om_core::library::keys`) : minuscules, mots alphanumériques séparés par une espace. Les accents sont conservés.
- La clé primaire rend un doublon impossible, même si deux scans écrivent en même temps.
- Quand deux séries reconnues sous des noms différents reçoivent le même identifiant TMDB, la clé de la seconde est reportée sur la première.

### `artwork`

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `id` | TEXT | PK | Exposé par `GET /api/v1/artwork/{id}` et `artwork://` |
| `media_item_id`, `series_id`, `season_id`, `album_id`, `artist_id`, `person_id` | TEXT | FK, cascade ; exactement une renseignée | Propriétaire |
| `kind` | TEXT | `poster`, `backdrop`, `thumb`, `cover`, `photo` | Usage |
| `hash` | TEXT | non nul | Empreinte du contenu, nom du fichier dans `$XDG_DATA_HOME/open-mosaik/artwork/` |
| `width`, `height` | INTEGER | > 0 | Dimensions après redimensionnement |
| `source_url` | TEXT | nullable | Origine, pour l'attribution |

### `person`, `credit`

| Table | Champ | Type | Contrainte | Rôle |
|---|---|---|---|---|
| `person` | `id` | TEXT | PK | |
| | `name` | TEXT | non nul | |
| | `tmdb_id` | INTEGER | unique si renseigné | |
| `credit` | `id` | TEXT | PK | |
| | `person_id` | TEXT | FK `person`, cascade | |
| | `media_item_id`, `series_id` | TEXT | FK, cascade ; exactement une renseignée | Œuvre créditée |
| | `job` | TEXT | `actor`, `director`, `writer`, `creator`, `composer` | Rôle |
| | `character` | TEXT | nullable | Personnage joué |
| | `ord` | INTEGER | défaut 0 | Ordre d'affichage |

### `genre`, `genre_link`

| Table | Champ | Type | Contrainte | Rôle |
|---|---|---|---|---|
| `genre` | `id` | INTEGER | PK | |
| | `name` | TEXT | unique, insensible à la casse | |
| `genre_link` | `genre_id` | INTEGER | FK `genre`, cascade | |
| | `media_item_id`, `series_id`, `album_id` | TEXT | FK, cascade ; exactement une renseignée ; unique avec `genre_id` | Œuvre classée |

## Appairage

### `paired_device`

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `id` | TEXT | PK | |
| `name` | TEXT | non nul | Nom affiché dans la liste des appareils |
| `token_hash` | BLOB | unique | Empreinte du jeton de session ; le jeton lui-même n'est jamais stocké |
| `created_at` | INTEGER | non nul | Date d'appairage |
| `last_seen` | INTEGER | nullable | Dernière requête authentifiée |

## Réglages

### `setting`

| Champ | Type | Contrainte | Rôle |
|---|---|---|---|
| `key` | TEXT | PK | Clé du catalogue (`network.timeout_ms`) |
| `value` | TEXT | non nul | Valeur typée sérialisée en JSON |
| `updated_at` | INTEGER | non nul | |

Les secrets n'y figurent jamais : ils vont dans le trousseau (§9).

## Recherche plein texte : `media_fts`

Table virtuelle FTS5, fournie par le SQLite embarqué de `sqlx` (compilé avec FTS5).

| Colonne | Indexée | Rôle |
|---|---|---|
| `media_item_id` | non | Lien vers `media_item.id` |
| `title` | oui | Copie de `media_item.title` |
| `context` | oui | Texte associé : nom de la série, de l'artiste, de l'album |

- **Tokenizer** `unicode61 remove_diacritics 2` : la casse et les accents sont ignorés, « ete » trouve « L'Été meurtrier ».
- **Index de préfixes** `2 3` : la recherche par début de mot (`ame*`) reste rapide pendant la saisie au clavier virtuel.
- **Table autonome**, et non à contenu externe : `media_item` a une clé `TEXT`, et son `rowid` implicite peut changer lors d'un `VACUUM`.
- **Synchronisation** : des déclencheurs sur `media_item` créent la ligne, suivent les changements de `title` et la suppriment. La colonne `context` est écrite par le repository de la médiathèque, qui connaît les relations série, album et artiste.

Exemple :

```sql
SELECT m.id, m.kind, m.title
FROM media_fts f
JOIN media_item m ON m.id = f.media_item_id
WHERE media_fts MATCH 'ame*'
ORDER BY f.rank
LIMIT 20;
```

Le texte saisi par l'utilisateur ne doit pas être passé tel quel à `MATCH` : la syntaxe FTS5 (`"`, `*`, `OR`, `NEAR`…) y est interprétée. Le repository de recherche devra mettre chaque mot entre guillemets avant d'ajouter `*`.
