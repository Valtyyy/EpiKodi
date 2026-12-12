# ADR 0010 : Identifiants des sources, port `CredentialStore` séparé de `SecretStore`

- **Statut :** Proposé
- **Date :** 2026-12-11

## Contexte

Une source SMB authentifiée a besoin d'un mot de passe (#39). [ADR-004](0004-client-smb-et-passerelle.md) (règle 6) et `ARCHITECTURE.md` §4 imposent que `sources.credential_ref` ne contienne qu'une référence vers le trousseau, sans repli en clair (C7). Un partage invité reste possible.

Le port existant ne convient pas tel quel :

- `SecretStore` (`crates/core/src/secrets.rs`) est indexé par `SecretKey`, une énumération fermée (`TmdbApiKey`), `Copy`, exportée vers TypeScript. `SettingsService` parcourt `SecretKey::ALL` et associe à chaque clé une variable d'environnement. Une clé par source, créée à l'exécution, n'entre pas dans ce modèle.
- [ADR-0008](0008-configuration-a-chaud-et-invariants.md) §5 fait de `SettingsService` le seul écrivain de `SecretStore`. Les identifiants d'une source appartiennent à la source, pas aux réglages.

Le format de `sources.location` pour SMB n'était pas défini (`docs/technique/modele-de-donnees.md`).

## Décision

1. **Port.** `om_core::CredentialStore` (`crates/core/src/credentials.rs`) expose `set`, `clear` et `get`, indexés par `CredentialRef`. Il réutilise `SecretValue` et `SecretError`. `get` est réservé aux fournisseurs de sources : jamais exposé par une commande Tauri ni une route HTTP (revue). `SecretStore`, `SecretKey` et `SettingsService` ne changent pas.
2. **Référence.** `CredentialRef` est la valeur de `sources.credential_ref`, validée à la construction : 1 à 128 caractères `[a-z0-9:_-]`.
3. **Implémentation.** `KeyringSecretStore` implémente aussi `CredentialStore`, avec les mêmes garde-fous qu'ADR-0008 §6 : lecture de `Locked` avant tout accès, thread dédié, budget de 8 s, aucun repli. L'entrée porte le service `open-mosaik` et l'utilisateur `source:<credential_ref>`. Le préfixe ne peut pas entrer en collision avec un identifiant de `SecretKey`, qui ne contient jamais `:` (test `credential_names_never_collide_with_settings_secrets`).
4. **Contenu.** Le trousseau ne contient que le mot de passe. Les champs non secrets sont dans `location` : `smb://[domaine;]utilisateur@hôte[:port]/partage[/dossier…]`, encodage `%` autorisé (`om_core::SmbLocation::parse`, réexporté par `infra`). Le type vit dans `core`, car `SourceService` construit l'adresse depuis les champs du formulaire (`SmbLocation::from_fields`, `to_url`) et la relit pour la modification. Un mot de passe dans l'URL est refusé. Sans utilisateur, la source est un partage invité et `credential_ref` est ignoré. Un utilisateur sans `credential_ref` n'ouvre jamais de session avec un mot de passe vide.
5. **Lecture.** `SmbSourceProvider` lit le mot de passe à chaque ouverture de session, jamais en cache : un mot de passe corrigé s'applique à la connexion suivante. Un mot de passe absent (pas de `credential_ref`, ou entrée vide dans le trousseau) donne `SourceError::CredentialsRefused`. Un trousseau verrouillé ou absent donne `SourceError::Unreachable` avec le message du trousseau, et aucune connexion n'est tentée.
6. **Identifiants refusés.** `SourceError::CredentialsRefused` (« identifiants refusés ») est distinct des pannes : `Logon Failure` et, à l'ouverture de session, `Access Denied` y sont associés (ADR-004 règle 2). Le coupe-circuit (#40) ne le compte pas.
7. **Pas de verrouillage de compte.** Chaque échec d'ouverture de session compte pour le verrouillage d'un compte de domaine Windows. Le fournisseur garde en mémoire le mot de passe refusé (`Logon Failure`) et répond `CredentialsRefused` sans contacter le serveur tant que le trousseau contient ce même mot de passe (test `refused_credentials_are_not_an_outage`). Un `Access Denied` à l'ouverture n'est pas mémorisé : l'ouverture de session a réussi, un droit accordé plus tard s'applique.

## Alternatives écartées

- **Variante `SecretKey::SourceCredential(String)`** : `SecretKey` perd `Copy`, `ALL` et `env_var()` n'ont plus de sens pour cette variante, et le type TypeScript change pour l'écran Paramètres sans raison. Rejeté.
- **Clé générique `SecretSlot { Setting(SecretKey), Source(String) }` dans `SecretStore`** : un seul port, mais tous les appelants de `SettingsService`, le faux et l'implémentation changent, et la règle d'écrivain unique d'ADR-0008 doit être réécrite. Rejeté, coût supérieur pour le même résultat.
- **Utilisateur et mot de passe ensemble dans le trousseau (JSON)** : l'utilisateur n'est pas un secret et le formulaire doit pouvoir l'afficher en modification. Rejeté.

## Conséquences

### Positives

- Les réglages et leurs types générés restent inchangés.
- Le mot de passe ne passe jamais par SQLite ni par les journaux. `SecretValue` garde son `Debug` masqué.
- Un faux `MemoryCredentialStore` (`om_core::testing`) permet de tester trousseau absent, verrouillé ou mot de passe manquant sans session D-Bus.

### Négatives et compromis

- Deux ports pour le même trousseau. L'implémentation est partagée.
- `SourceService` (#43) est l'écrivain de `CredentialStore` : il écrit le mot de passe à l'ajout et à la modification, et efface l'entrée lors du passage en accès invité ou de la suppression d'une source.

### Risques et suivi

- Tests d'intégration `crates/infra/tests/smb_samba.rs` (ignorés par défaut) : NTLM, invité via `/GUEST`, mauvais mot de passe, partage inconnu. Ils passent contre le Samba 4.17 du spike 2.3 en local (2026-12-11). Leur exécution en CI relève de #44.
- Le test du trousseau réel (`real_credential_roundtrip`) est ignoré, car il touche la session de l'utilisateur.
- **Limite connue :** `SourceHealth` n'a pas d'état « identifiants refusés ». `SmbSourceProvider::health` renvoie donc `Unreachable` dans ce cas. Le registre (#40) doit lire `CredentialsRefused` depuis les autres appels, ou le port doit évoluer par un nouvel ADR. Le test de connexion (#43) lit le premier élément de `enumerate` après un `Unreachable` pour distinguer ce cas, sans changer le port.
- **Limite connue :** un mot de passe corrigé côté serveur sans changement dans le trousseau n'est pas retenté avant une nouvelle saisie.
- **Hypothèse :** `Access Denied` à l'ouverture de session signifie toujours des identifiants insuffisants, et jamais une panne. C'est vrai sur Samba. Windows et NAS ne sont pas mesurés (ADR-004).
