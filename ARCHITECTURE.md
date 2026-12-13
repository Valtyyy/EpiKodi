# Architecture d'Open Mosaik

Media center de salon pour Linux, piloté depuis le navigateur d'un smartphone. Ce document répond au sujet `docs/EpiKodi_PGE3.pdf` (rubrique « Architecture » de la documentation technique). Il décrit les composants, les flux de données et les choix de stack.

> **Statut : proposition, novembre 2026.** Rien n'est encore implémenté. Le dépôt ne contient que le scaffold Tauri (voir [§15](#15-écarts-avec-le-scaffold-actuel)). Une hypothèse bloquante reste à valider : la superposition de l'interface sur la vidéo ([§5.2](#52-affichage-de-la-vidéo--le-risque-n1)).

## 1. Les contraintes qui structurent tout

Sept exigences déterminent l'architecture : C1 à C6 viennent du sujet, C7 est un choix du binôme. Le reste en découle.

| # | Exigence du sujet | Conséquence |
|---|---|---|
| C1 | Lecture par une vraie bibliothèque, « jamais par le lecteur intégré […] Electron, Tauri » | libmpv côté Rust, composée nativement avec le webview. Aucune balise `<video>` ni `<audio>`. |
| C2 | Extensions dans un processus séparé, permissions appliquées par le produit, système conçu par le groupe | Un processus hôte par extension. Toute capacité passe par un courtier situé dans le processus principal. |
| C3 | Installation et désinstallation sans redémarrer ni recompiler | Extensions interprétées et chargées à l'exécution. Pas de plugin Tauri ni de `dlopen`. |
| C4 | Télécommande : page web servie par le media center, sans installation | Serveur HTTP/WebSocket embarqué, indépendant de l'IPC Tauri, branché sur les mêmes services. |
| C5 | Tests sans réseau, sur une seule commande, intégrés à la CI | Cœur métier sans dépendance à Tauri, GTK ou libmpv. Toute entrée-sortie passe par un port injecté. |
| C6 | Un partage lent ou absent ne doit pas dégrader la médiathèque | Aucun appel réseau sur un chemin de lecture de l'interface. Une source injoignable n'est jamais interprétée comme « fichiers supprimés ». |
| C7 | Tout est configurable depuis les paramètres de l'application : clé TMDB, adresse de la télécommande, sources SMB, etc. | Réglages typés, appliqués à chaud, sans fichier à éditer ni redémarrage ([§9](#9-configuration)). |

## 2. Vue d'ensemble

Le processus principal contient toute la logique. Deux transports, l'IPC Tauri pour la télé et HTTP/WebSocket pour le téléphone, appellent **les mêmes instances de services**.

```mermaid
flowchart TB
    subgraph Phone["Téléphone (Safari / Chrome)"]
        Remote["Télécommande<br/>ui/remote"]
    end

    subgraph Main["Processus principal (Tauri)"]
        subgraph Window["Fenêtre GTK"]
            TV["Interface de salon<br/>ui/tv dans WebKitGTK"]
            GL["Surface vidéo<br/>GtkGLArea"]
        end

        Commands["Commandes Tauri<br/>State&lt;'_, Service&gt;"]
        Api["API de contrôle axum<br/>State&lt;Service&gt;"]
        Services["Services métier<br/>crates/core"]
        Gateway["Passerelle de flux<br/>127.0.0.1 uniquement"]
        Broker["Courtier d'extensions<br/>contrôle des permissions"]
        Mpv["libmpv"]
        Db[("SQLite + FTS5")]
        Art[("Cache d'images")]
    end

    subgraph Hosts["Un processus par extension"]
        Host["ext-host<br/>QuickJS + bac à sable"]
    end

    Smb[("Partages SMB")]
    Local[("Dossiers locaux")]
    Web["TMDB, MusicBrainz,<br/>Cover Art Archive"]

    TV -- "invoke / événements" --> Commands
    Remote -- "REST + WebSocket, LAN" --> Api
    Commands --> Services
    Api --> Services
    Services --> Db
    Services --> Art
    Services --> Mpv
    Services --> Local
    Services --> Smb
    Services -- "hors ligne toléré" --> Web
    Services --> Broker
    Broker <-- "JSON-RPC sur stdio" --> Host
    Mpv --> GL
    Mpv -- "HTTP Range" --> Gateway
    Gateway --> Smb
```

### Découpage du dépôt

La séparation en crates rend la règle de dépendance vérifiable par le compilateur : `core` ne peut pas importer Tauri, puisqu'il ne figure pas dans son `Cargo.toml`.

```text
.
├── Cargo.toml             # workspace
├── crates/
│   ├── core/              # domaine, services, ports. Aucune dépendance native.
│   ├── infra/             # SMB, TMDB, MusicBrainz, secrets, images, horloge
│   ├── repo/              # om-repo : SQLite, migrations, repositories (ADR-0009)
│   ├── player-mpv/        # PlayerEngine via libmpv
│   ├── remote-api/        # routeur axum, passerelle de flux
│   ├── ext-host/          # binaire : QuickJS + bac à sable
│   └── ext-protocol/      # messages JSON-RPC, manifeste, permissions
├── src-tauri/             # racine de composition, commandes, surface GTK
├── ui/
│   ├── tv/                # React, interface 10 pieds
│   ├── remote/            # React, télécommande (embarquée dans le binaire)
│   └── shared/            # types générés, client d'API, composants, feuille Tailwind commune
├── extensions/            # catalogue domaine public, widget météo, cas hostiles
├── themes/                # JSON Schema des thèmes, thème par défaut (default/), format : themes/README.md
├── scripts/               # installation de la médiathèque de démo
└── docs/                  # utilisateur, technique, ADR, guide d'extensions
```

Sens des dépendances : `src-tauri → {infra, om-repo, player-mpv, remote-api} → core`. `core` ne dépend d'aucune autre crate applicative, à part `ext-protocol` qui ne contient que des types.

## 3. Injection de dépendances

### Le principe

Trois règles :

1. **Injection par constructeur.** Un service reçoit ses dépendances dans `new()`. Il ne connaît ni `AppHandle` ni `State`.
2. **`State` s'arrête à la frontière.** Seules les commandes Tauri résolvent les services par `State<'_, T>`. Les handlers axum font de même avec l'extracteur `State<T>` d'axum.
3. **Une seule racine de composition.** `src-tauri/src/bootstrap.rs` est le seul fichier qui connaît à la fois les services et les implémentations concrètes.

Il y a deux niveaux d'abstraction :

| | Service | Port |
|---|---|---|
| **Nature** | `struct` concrète, logique métier | `trait`, accès au monde extérieur |
| **Exemples** | `LibraryService`, `PlaybackService` | `MediaRepository`, `PlayerEngine`, `SourceProvider` |
| **Injecté sous la forme** | Valeur `Clone` | `Arc<dyn Port>` |
| **En test** | Le vrai service | Un faux en mémoire |

Les services restent concrets, car un trait par service n'apporterait rien : on ne remplace que les bords du système.

### Le service comme poignée clonable

`State<'_, T>` recherche par type, et `T` doit être `Send + Sync + 'static`. En rendant chaque service peu coûteux à cloner, on obtient exactement `State<'_, LibraryService>`, sans `Arc<...>` dans les signatures. La même instance logique peut alors être partagée avec axum et les tâches de fond.

```rust
// crates/core/src/library/service.rs
#[derive(Clone)]
pub struct LibraryService {
    media: Arc<dyn MediaRepository>,
    progress: Arc<dyn ProgressRepository>,
    events: EventBus,
}

impl LibraryService {
    pub fn new(
        media: Arc<dyn MediaRepository>,
        progress: Arc<dyn ProgressRepository>,
        events: EventBus,
    ) -> Self {
        Self { media, progress, events }
    }

    pub async fn list_movies(&self, query: MovieQuery) -> Result<Page<MovieDto>, AppError> {
        self.media.list_movies(query).await
    }
}
```

```rust
// src-tauri/src/commands/library.rs : traduction uniquement, aucune logique
#[tauri::command]
pub async fn list_movies(
    library: State<'_, LibraryService>,
    query: MovieQuery,
) -> Result<Page<MovieDto>, AppError> {
    library.list_movies(query).await
}
```

```rust
// crates/remote-api/src/library.rs : même service, autre transport
async fn list_movies(
    State(library): State<LibraryService>,
    _device: PairedDevice,
    Query(query): Query<MovieQuery>,
) -> Result<Json<Page<MovieDto>>, ApiError> {
    Ok(Json(library.list_movies(query).await?))
}
```

Un état mutable, s'il en faut, reste privé au service (`Arc<RwLock<_>>`, `watch`). Il n'y a donc aucun `Mutex` dans les signatures de commandes.

### La racine de composition

```rust
// src-tauri/src/bootstrap.rs
pub struct Services {
    pub sources: SourceService,
    pub scan: ScanService,
    pub library: LibraryService,
    pub metadata: MetadataService,
    pub playback: PlaybackService,
    pub extensions: ExtensionService,
    pub pairing: PairingService,
    pub input: InputService,
    pub settings: SettingsService,
    pub remote: RemoteServerService,
}

pub fn register(app: &App, services: Services) {
    // Sans `..` : ajouter un champ sans l'enregistrer casse la compilation.
    let Services { sources, scan, library, metadata, playback,
                   extensions, pairing, input, settings, remote } = services;
    app.manage(sources);
    app.manage(scan);
    // ...
}
```

### Pièges de `State` à traiter dès le départ

| Comportement de Tauri | Parade |
|---|---|
| Un `State<'_, T>` non enregistré n'est détecté qu'à l'appel de la commande. | Déstructuration exhaustive ci-dessus, plus un test de démarrage qui appelle `try_state` pour chaque service. |
| La résolution se fait par type : deux valeurs du même type ne cohabitent pas. | Un type par service. Pas de `manage` direct d'un `Arc<dyn Port>`. Les ports restent internes aux services. |
| Une commande `async` prenant `State<'_, T>` doit renvoyer un `Result` ([doc](https://tauri.app/develop/state-management/)). | Toutes les commandes renvoient `Result<_, AppError>`. |
| Une commande peut être appelée dès que la page est chargée. | `create: false` sur la fenêtre : elle est créée dans `setup`, **après** `register`. |

### Graphe des services

Le graphe doit rester acyclique, ce que garantit la construction dans `bootstrap.rs` : un cycle ne peut tout simplement pas s'y écrire. Quand un service doit réagir à un autre sans en dépendre, il passe par l'`EventBus`.

```mermaid
flowchart LR
    Input[InputService] --> UiBridge{{UiBridge}}
    Pairing[PairingService] --> Device{{DeviceRepository}}
    Playback[PlaybackService] --> Engine{{PlayerEngine}}
    Playback --> Progress{{ProgressRepository}}
    Playback --> Registry[SourceRegistry]
    Library[LibraryService] --> Media{{MediaRepository}}
    Library --> Works{{LibraryRepository}}
    Library --> Progress
    Scan[ScanService] --> Registry
    Scan --> Media
    Scan --> Library
    Enrichment[EnrichmentService] --> Works
    Enrichment --> Jobs{{EnrichmentRepository}}
    Enrichment --> Providers{{MetadataProvider}}
    Enrichment --> Art{{ArtworkStore}}
    Sources[SourceService] --> Registry
    Sources --> Credentials{{CredentialStore}}
    Sources --> Factory{{SourceProviderFactory}}
    Sources --> SourceRepo{{SourceRepository}}
    Extensions[ExtensionService] --> Runtime{{ExtensionRuntime}}
    Extensions --> Registry
    Extensions --> Media
    Settings[SettingsService] --> SettingsRepo{{SettingsRepository}}
    Settings --> Secrets
    Remote[RemoteServerService] --> Settings
```

Les autres services ne dépendent pas de `SettingsService` : ils reçoivent une vue en lecture seule (§9), omise ici pour la lisibilité.

Hexagones : ports. `SourceRegistry` découple la médiathèque des extensions : une extension y inscrit un `SourceProvider`, et le scan ne sait pas d'où il vient.

### Ports

| Port | Implémentation réelle | Faux pour les tests |
|---|---|---|
| `MediaRepository`, `LibraryRepository`, `EnrichmentRepository`, `SourceRepository`, `ProgressRepository`, `DeviceRepository`, `ExtensionRepository`, `SettingsRepository` | SQLite via `sqlx` (`om-repo`) | `MemoryRepositories` (état partagé) ; la même suite de contrat tourne aussi sur SQLite `:memory:` ([ADR-0009](docs/adr/0009-persistance-dans-om-repo.md)) |
| `SourceProvider` | Dossier local, SMB, extension | Arborescence en mémoire avec pannes programmables |
| `MetadataProvider`, `MusicMetadataProvider` | TMDB, MusicBrainz + Cover Art Archive (`OfflineMetadataProvider` si le client HTTP ne peut être créé) | Réponses enregistrées |
| `AudioTagReader` | `lofty`, sur le pool `spawn_blocking` borné, via `SourceProvider::read_at` (local comme SMB) | Tags programmés par chemin |
| `ArtworkStore` | Fichiers dans le répertoire de données | En mémoire |
| `SecretStore` | Secret Service (`keyring`) | En mémoire |
| `CredentialStore` | Secret Service (`keyring`), entrée `source:<credential_ref>` ([ADR-0010](docs/adr/0010-identifiants-des-sources.md)) | En mémoire |
| `SourceProviderFactory` | `DefaultSourceProviderFactory` (`infra`) : dossier local ou partage SMB | Fournisseurs en mémoire par emplacement, demandes enregistrées |
| `PlayerEngine` | libmpv | Moteur scripté, émet des événements à la demande |
| `ExtensionRuntime` | Processus `ext-host` | Hôte en mémoire |
| `UiBridge` | `AppHandle::emit` | Enregistreur |
| `Clock` | Horloge système | Horloge manuelle (expiration des codes, reprise) |

Les ports utilisés en `dyn` et comportant des méthodes `async` passent par `async-trait`.

### Modèle d'exécution

| Fil | Rôle | Règle absolue |
|---|---|---|
| Principal GTK | Boucle GTK, rendu GL de mpv | Aucun appel bloquant, en particulier aucun appel libmpv hors rendu |
| Runtime Tokio | Services, axum, I/O asynchrones | Pas de calcul long ni d'appel synchrone |
| Fil `mpv` dédié | Commandes vers mpv, boucle d'événements | Seul à parler à l'API cliente de mpv |
| Pool `spawn_blocking` | Lecture de tags audio, parcours de disque local | Taille bornée par sémaphore |
| Processus `ext-host` | Une extension | Communique uniquement via stdio |

## 4. Médiathèque

### Sources

Le port `SourceProvider` unifie dossiers locaux, SMB et catalogues d'extensions :

```rust
#[async_trait]
pub trait SourceProvider: Send + Sync {
    async fn health(&self) -> SourceHealth;
    fn enumerate(&self) -> BoxStream<'_, Result<SourceEntry, SourceError>>;
    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError>;
    async fn read_at(&self, entry: &EntryRef, offset: u64, buf: &mut [u8]) -> Result<usize, SourceError>;
}

pub enum PlaybackLocator {
    LocalPath(PathBuf),   // dossier local : mpv lit directement
    Gateway { entry: EntryRef, size: u64 }, // SMB : mpv lit via la passerelle de flux
    RemoteUrl(Url),       // extension : domaine vérifié par le courtier
}
```

`SourceEntry` porte un identifiant stable, une taille, une date de modification et des indices de métadonnées facultatifs. Une extension peut ainsi fournir directement titre et affiche, sans passer par la reconnaissance de nom de fichier.

**Santé d'une source.** Un moniteur de fond maintient `Online | Slow | Unreachable`. Chaque appel distant a un délai maximal. Après plusieurs échecs, le coupe-circuit rend la source `Unreachable` immédiatement, sans nouvelle attente. L'état est diffusé à l'interface, qui l'affiche en clair et grise les médias concernés. Les données de la médiathèque viennent toujours de SQLite (C6).

Le `SourceRegistry` (`crates/core/src/source_registry.rs`) porte ces règles. Le scan et la lecture reçoivent une poignée qui enveloppe le provider inscrit : chaque appel est borné par `network.timeout_ms`, et les erreurs propres à un fichier ne comptent pas. Les seuils par défaut viennent d'[ADR-0004](docs/adr/0004-client-smb-et-passerelle.md) : ouverture après 3 échecs réseau ou 2 timeouts consécutifs, sonde toutes les 15 s, `Slow` au-delà d'une latence médiane de 1 s et retour à `Online` sous 500 ms. Un changement d'état est publié sur l'`EventBus` (`AppEvent::SourceHealthChanged`) et envoyé à l'interface (`UiEvent::SourceHealth`). L'état initial s'obtient par la commande `get_source_health`.

**Identifiants SMB.** `sources.credential_ref` ne contient qu'une référence vers le Secret Service. Si aucun trousseau n'est disponible, l'ajout d'une source authentifiée échoue avec un message explicite plutôt que de stocker le mot de passe en clair. Un partage invité reste possible.

**Gestion des sources.** `SourceService` (`crates/core/src/source_service.rs`) ajoute, modifie, supprime et teste les dossiers locaux et les partages SMB. Il est le seul écrivain de `CredentialStore` ([ADR-0010](docs/adr/0010-identifiants-des-sources.md)). Il construit les fournisseurs par le port `SourceProviderFactory`, et les inscrit dans le `SourceRegistry` au démarrage, à l'ajout et à chaque modification.

- **Validation.** Le formulaire envoie les champs tels que saisis (`SourceDraft`). Rust les valide un par un : chaque erreur nomme son champ (`name`, `path`, `host`, `port`, `share`, `folder`, `domain`, `user`, `password`) et porte une suggestion. L'adresse `smb://` est construite et relue par `om_core::SmbLocation`.
- **Mot de passe.** À l'ajout, la ligne SQLite est insérée d'abord, ce qui réserve son identifiant, puis le mot de passe est écrit dans le trousseau. Si le trousseau échoue, la ligne est retirée et rien n'est enregistré. Sans nouveau mot de passe, une modification garde l'ancien, seulement si le serveur, le port, le domaine et l'utilisateur sont inchangés : un mot de passe enregistré n'est jamais envoyé à un autre compte ni à une autre machine, ni par l'enregistrement ni par le test. Le passage en accès invité l'efface, comme la suppression de la source.
- **Modification.** Le fournisseur n'est remplacé que si l'adresse ou l'entrée du trousseau change : un simple renommage garde le coupe-circuit et l'état de santé. L'interface relance un scan après un ajout ou un changement d'adresse.
- **Test de connexion.** `test` appelle `SourceProvider::health` sur un fournisseur non inscrit, borné par `network.timeout_ms`. Si la source répond `Unreachable`, le premier élément de `enumerate` distingue des identifiants refusés (erreur liée au mot de passe, ou à l'utilisateur pour un accès invité) d'une panne. Le fournisseur SMB garde en mémoire le mot de passe refusé : ce second appel ne coûte pas un second échec d'ouverture de session. Sans réponse, le résultat est « non vérifié » et l'enregistrement reste possible (§9).
- **Suppression.** La source et ses fichiers quittent la base, le fournisseur est retiré du registre et l'entrée du trousseau est effacée. Rien n'est supprimé sur le disque ni sur le partage.
- **Sources d'extension.** Elles sont listées en lecture seule : leur extension les inscrit et les gère.

### Algorithme de scan

Le scan se fait en deux temps, pour que la découverte des fichiers ne dépende ni d'internet ni de l'enrichissement.

```mermaid
flowchart TD
    A[Déclenchement : manuel, démarrage, périodique] --> B{Source joignable ?}
    B -- non --> C[Abandon, aucun fichier modifié<br/>source marquée injoignable]
    B -- oui --> D[Parcours, nouvelle génération]
    D --> E{Chemin connu ?}
    E -- non --> F[Ajouté]
    E -- oui --> G{Taille ou date différente ?}
    G -- oui --> H[Modifié]
    G -- non --> I[Inchangé : génération seule]
    F --> J[Reconnaissance et tags]
    H --> J
    J --> K[Écriture par lots en transaction]
    I --> K
    K --> L{Parcours terminé sans erreur ?}
    L -- oui --> M[Génération antérieure = supprimés<br/>marqués absents, purge différée]
    L -- non --> N[Pas de détection de suppression]
    M --> O[File d'enrichissement]
    N --> O
```

Trois garde-fous :

- **Un parcours interrompu ne supprime rien.** Sans cette règle, une coupure réseau en plein scan viderait la médiathèque.
- **Suppression en deux temps.** `missing_since` conserve la progression et les favoris pendant une période de grâce, si un disque revient plus tard.
- **Corrections protégées.** `match_locked` empêche un nouveau scan d'écraser une correction manuelle.

Le `ScanService` (`crates/core/src/scan.rs`) sépare la lecture de l'écriture :

- **`scan(source)`** ne fait que lire. Il compare le parcours à la base et renvoie un `ScanPlan`, la liste des changements : ajouté, modifié, inchangé, revenu, absent. Toute erreur de parcours renvoie `Err` et rien n'est écrit. Une source déjà `Unreachable` dans le registre n'est pas parcourue. Un nom `Unsupported` est ignoré. Un dossier `Unlisted` ne produit aucun « absent » sous lui.
- **Tags audio.** Pendant `scan`, les fichiers audio ajoutés, modifiés ou revenus (reconnus à leur extension) passent par l'`AudioTagReader`, quelques-uns à la fois (`library.scan_parallelism`). Un fichier inchangé n'est relu que s'il n'a pas encore de tags enregistrés. Le plan porte, par chemin, les tags du fichier complétés champ par champ par l'arborescence `Artiste/Album/01 - Titre`, et `apply` les enregistre avec le fichier (table `audio_tags`), dans la même transaction. Un artiste tagué sans artiste d'album sert aussi d'artiste d'album, avant tout nom de dossier. Un fichier sans tag ou illisible garde ce que disent ses dossiers. Un fichier lent une fois n'a pas de tags enregistrés et sera relu au scan suivant. Aucun des deux n'interrompt le scan. Seule une panne l'interrompt, comme un parcours, sans rien écrire (C6) : des délais dépassés répétés ouvrent le coupe-circuit et deviennent une panne. Des tags enregistrés sont effacés si le fichier change sans être relu. La reconnaissance (EPIC 06) les transformera en pistes.
- **`apply(plan)`** écrit. Il passe la source de la génération du plan à la suivante en une seule opération (comparer et incrémenter) : un plan refusé parce qu'un autre scan a été appliqué entre-temps ne consomme aucune génération. Il écrit ensuite les fichiers vus par lots de 500 (une transaction par lot), puis seulement marque les absents par leurs identifiants, par lots aussi. Un échec en cours de route ne marque donc aucun fichier absent à tort. `last_scan_at` n'est mis à jour que si le parcours était complet (aucun dossier `Unlisted`). En dernier, `apply` lance la reconnaissance des fichiers de la source (ci-dessous). Le scan est alors écrit : un échec de la reconnaissance est journalisé sans faire échouer le scan, et le scan suivant reprend les fichiers toujours sans œuvre. Un fichier modifié garde alors son œuvre précédente jusqu'à sa prochaine modification : la modification n'est pas enregistrée.
- **`rescan(source)`** enchaîne scan, application et purge de cette source, une seule fois à la fois par source. Un échec de la purge est journalisé sans masquer le rapport du scan déjà écrit. C'est le déclenchement manuel (commande `rescan_source`). `run_periodic` le lance sur toutes les sources au démarrage puis à intervalle régulier.
- **Purge.** Supprime les fichiers d'une source absents depuis plus de `library.purge_grace_days`. Elle est limitée à la source scannée : purger une autre source pourrait supprimer un fichier que son scan en cours s'apprête à marquer comme revenu. L'œuvre, sa progression et ses favoris restent : un fichier revenu avant la purge garde son identifiant et son lien vers l'œuvre.

La performance exigée (1 000 fichiers) est mesurée par phase sur une arborescence générée : parcours, reconnaissance et écriture séparément, en local et sur le Samba de test. Les résultats vont dans la documentation d'exploitation.

### Reconnaissance

Fonctions pures dans `core::recognition`, sans I/O, testées sur un corpus de cas difficiles en table (`recognition/fixtures/*.yaml`) :

1. Normalisation : séparateurs, retrait des marqueurs techniques (`1080p`, `x265`, groupes).
2. Épisodes : `S01E02`, `1x02`, `Saison 1/Episode 2` (le dossier parent sert d'indice).
3. Films : titre et année, `Titre (2004)`, `Titre.2004.mkv`.
4. Musique : tags via `lofty` en priorité, puis arborescence `Artiste/Album/`.
5. Résultat : champs extraits et **score de confiance**. Sous le seuil, le média passe à « à vérifier ».

`om_core::recognize(entry, tags, current_year)` (`crates/core/src/recognition/`) aiguille par extension : audio vers une piste, vidéo vers un épisode si un motif est trouvé, sinon vers un film. Les autres fichiers (`.nfo`, `.srt`, images) donnent `None`. Le résultat est un `Recognition` : un `Guess` (film, épisode ou piste) et une confiance entre 0 et 1.

- **Normalisation.** `.`, `_`, les espaces et les parenthèses séparent les mots. Les blocs `[...]` et `{...}` sont retirés. Le titre s'arrête au premier marqueur technique (résolution, codec, source, audio, langue, édition), groupe de diffusion compris. Les sigles (`S.W.A.T.`), les traits d'union (`Spider-Man`), la casse et les accents sont conservés. `web`, `limited` et `internal` ne sont jamais des marqueurs. `french`, `multi`, `proper`, `extended`, `unrated`, `remastered`, `imax`, `dvd` et `dv` sont aussi des mots de titre (`The French Dispatch`) : ils ne coupent qu'après une année ou un numéro d'épisode, ou juste avant un autre marqueur.
- **Épisodes.** `S01E02`, `S2016E05` (saison numérotée par année), `S01E02E03` (épisode double, si le second numéro suit le premier), `S01 E02`, `1x02`. `1x02` exige un nom de série avant lui ou un dossier de saison : `10x10.2018` est un film, `1920x1080` n'est jamais un épisode. Sans motif, un dossier parent `Saison 1`, `Season 03` ou `S01` (suivi au plus d'une année, de parenthèses ou de marqueurs : `Season 1 (2005)`) et un nom `Episode 2`, `E02` ou `02 - Titre` suffisent. La série vient des mots avant le motif, sinon du premier dossier qui n'est ni une saison ni un dossier de médiathèque (`Séries`, `Films`, `TV Shows`, `Musique`…). Une année en fin de nom de série est rangée à part (`Doctor.Who.2005`).
- **Films.** L'année retenue est la dernière écrite après le titre, entre parenthèses d'abord : `2001.A.Space.Odyssey.1968` donne 1968, `Blade Runner 2049 (2017)` donne 2017. Une année seule est un titre (`1917`), comme une année postérieure à l'an prochain : `Blade.Runner.2049.1080p` n'a pas d'année et passe « à vérifier ». L'année courante vient du `Clock` (`year_from_unix_ms`). Sans année dans le nom, un dossier parent `Titre (Année)` nomme le film si le fichier porte le même titre ou un nom générique (`movie.mkv`). Un dossier sans année (`Films/`) ou une collection ne renomme jamais un fichier.
- **Pistes.** Les tags sont complétés par l'arborescence (`AudioTags::or`). Un dossier de médiathèque (`Musique/`) n'est jamais un artiste : `Musique/Discovery/01.mp3` ne donne ni artiste ni album par son chemin.

Score par règle, fixe, sans valeur de probabilité :

| Cas | Score |
|---|---|
| Épisode `S01E02` | 0,95 |
| Épisode `1x02` | 0,85 |
| Épisode par dossier de saison | 0,75 |
| Série prise dans un dossier | −0,10 |
| Film, année entre parenthèses | 0,90 |
| Film, année seule ou prise dans le dossier | 0,80 |
| Film sans année | 0,50 |
| Piste : tags titre, artiste et album | 0,95 |
| Piste : complétée par l'arborescence | 0,70 |
| Piste : titre seul | 0,40 |
| Titre vide ou d'un seul caractère | 0,20 au plus |

Le seuil « à vérifier » par défaut est `DEFAULT_REVIEW_THRESHOLD` (0,6). `Recognition::needs_review` le reçoit en paramètre : le réglage du seuil (§9, Métadonnées) le remplacera. Le corpus est dans `crates/core/src/recognition/fixtures/` (`normalize`, `movies`, `episodes`, `music`, `other`). Il est embarqué à la compilation (`include_str!`) et lu par `serde-saphyr`, une dépendance de test uniquement. Un échec liste tous les cas en erreur.

**Création des œuvres.** `LibraryService::recognize_source` (`crates/core/src/library.rs`) s'exécute à la fin de chaque `apply`, donc à chaque scan manuel, au démarrage ou périodique. Il ne demande ni réseau ni clé.

- **Fichiers traités.** Les fichiers présents sans œuvre, et les fichiers modifiés (leurs tags ont pu changer). Les autres fichiers (`.nfo`, `.srt`, images) restent sans œuvre.
- **Œuvres créées.** Un film (titre, année) ; un épisode avec sa série et sa saison ; une piste avec son artiste, l'artiste de l'album et l'album. Le fichier est rattaché à l'œuvre (`media_file.media_item_id`), et `match_confidence` reçoit le score. Sous le seuil, l'œuvre est « à vérifier » (`MediaItem::needs_review`).
- **Sans doublon.** Chaque œuvre, série, artiste et album porte une clé de reconnaissance (table `match_key`, `library::keys`) : nom normalisé (minuscules, mots alphanumériques), année, numéros. Un rescan, une deuxième copie d'un film ou un nouvel épisode retrouvent la même ligne. La clé vient de ce qui a été reconnu, pas du titre affiché : l'enrichissement peut renommer « Doctor.Who » sans casser le rescan suivant. Une piste sans album, ou un titre illisible, reçoit une clé propre à son fichier : rien ne permet de la rapprocher d'une autre.
- **Corrections protégées.** Un fichier dont l'œuvre a `match_locked` n'est jamais rattaché ailleurs.
- **Atomicité.** `LibraryRepository::attach_works` crée œuvres, parents, liens et tâches d'enrichissement dans une même transaction, par lots de 200. Une œuvre ne peut donc pas exister sans sa tâche.

### Enrichissement et cache

- File persistante en base (`enrichment_job`) : elle survit à un redémarrage et se relance au retour du réseau.
- Limitation par fournisseur (MusicBrainz : 1 requête/s et `User-Agent` identifiant, selon ses conditions), plus une reprise avec délai croissant.
- Recherche, classement des candidats, puis application au-dessus du seuil de confiance. Sinon, les candidats sont conservés pour la **correction manuelle**, qui ne relance pas de requête.

**Exécuteur.** `EnrichmentService::run` (`crates/core/src/enrichment.rs`) est lancé au démarrage par `lib.rs` et arrêté à la fermeture (`shutdown`). Rien ne l'attend sur un chemin de l'interface : un échec ne finit que dans la ligne de la tâche (C6).

| Point | Règle |
|---|---|
| Voies | Une par fournisseur (TMDB, MusicBrainz), en parallèle. Une tâche à la fois par voie : c'est la limitation par fournisseur, en plus du 1 req/s de MusicBrainz. |
| États | `pending` → `running` → `done` ou `failed`. Une erreur réessayable remet `pending` avec `next_attempt_at` plus tard. |
| Délai croissant | 30 s × 2^(essais − 1), plafonné à 15 min, ou `Retry-After` s'il est plus long. Horloge injectée (`Clock`), dates en base. Une erreur réessayable (`is_retryable` : réseau, 5xx, 429) n'est jamais définitive. |
| Sonde | Après un échec réessayable, la voie entière attend le même délai : une seule tâche sonde le fournisseur, au lieu que chaque tâche échoue à son tour. |
| Pas de clé | `Disabled` (aucune clé TMDB) ou `InvalidKey` met en attente (`parked`) toutes les tâches TMDB en attente : `next_attempt_at` au maximum, aucun essai compté, un seul message de journal. |
| Échec définitif | Introuvable, réponse inattendue : `failed`, avec le code d'erreur (jamais de secret). |
| Ambiguïté | Plusieurs résultats proches : 5 candidats au plus dans `match_candidate`, rien n'est appliqué, la tâche est `done`. |
| Verrou | `match_locked` est vérifié avant la recherche et dans la transaction d'écriture : une correction manuelle faite pendant une tâche n'est jamais écrasée. |

**Reprise.**

- **Au démarrage**, les tâches restées `running` après un arrêt brutal repassent `pending`, et toutes les tâches en attente sont dues : la clé peut venir de l'environnement, le réseau peut être revenu.
- **À l'enregistrement d'une clé**, `SettingsService` signale le changement de secret (`SettingsView::secrets_changed`), sans lecture du trousseau en boucle. Les tâches TMDB reprennent.
- **Au retour du réseau**, une source qui repasse `Online` (`AppEvent::SourceHealthChanged`) relance toutes les voies aussitôt, sauf les tâches mises en attente faute de clé : le réseau ne rend pas la clé, et une clé refusée coûterait une requête à chaque retour. Sinon, le délai plafonné garantit une sonde au moins toutes les 15 minutes.
- **Après un scan**, `AppEvent::LibraryChanged` réveille l'exécuteur pour les nouvelles œuvres.

**Écriture.** Films : titre, titre original, année, résumé, durée (celle du fichier prime), genres, distribution (20 premiers rôles), affiche et fond. Séries : mêmes champs au niveau de la série ; si une autre série porte déjà le même identifiant TMDB, l'épisode et la clé de sa série la rejoignent, et la série vidée est supprimée. Épisodes : titre, résumé, date de diffusion, titre et affiche de la saison, vignette. Albums : identifiant MusicBrainz de l'édition, année, identifiant de l'artiste, pochette ; la première piste d'un album l'enrichit, les suivantes le trouvent fait et ne coûtent aucune requête. Une image introuvable (404) est ignorée ; une panne pendant un téléchargement refait toute la tâche plus tard.
- Images redimensionnées dans `$XDG_DATA_HOME/open-mosaik/artwork/`, nommées par empreinte. On utilise le répertoire de données plutôt que le cache XDG, qui peut être purgé, car la médiathèque doit rester consultable hors ligne.
- Format : JPEG (qualité 85), dans une boîte par type d'image (affiche 500×750, fond 1280×720, vignette 400×400, pochette 600×600, photo 300×450), sans agrandissement. Le nom est le SHA-256 du fichier ; l'écriture passe par un fichier temporaire puis un renommage. Le répertoire est celui de la base SQLite (`app_data_dir`), sous-dossier `artwork/`.
- Servies à la télé par un schéma d'URI Tauri (`artwork://localhost/<id>` sous Linux), au téléphone par `GET /api/v1/artwork/{id}` authentifié (route préparée dans `remote-api`, montée avec l'authentification des appareils, #79).
- L'attribution TMDB et MusicBrainz figure dans un écran « À propos ».

**Clé TMDB.** Saisie dans les paramètres et conservée dans le trousseau (§9). Sans clé, l'enrichissement films et séries est désactivé avec un message, et le reste du produit fonctionne. Dès qu'une clé valide est enregistrée, la file d'enrichissement reprend, sans redémarrage.

## 5. Lecture

### 5.1 Moteur

`libmpv` via `libmpv2` (7.x), derrière `PlayerEngine`. Il couvre MP4, MKV et WebM, le choix de la piste audio et les SRT nativement.

| Fonction | Réalisation |
|---|---|
| Piste audio | Propriété `track-list`, sélection par `aid` |
| Sous-titres SRT | Fichier voisin détecté au scan, chargé par `sub-add` |
| Reprise | Position enregistrée toutes les 10 s et à la pause, à l'arrêt et à la fermeture |
| Statut vu | Automatique au-delà de 90 % de la durée |
| Épisode suivant | Sur `end-file` avec raison `eof`, proposé avec un compte à rebours annulable |
| File musicale | Gérée par `PlaybackService`, jamais dans la playlist de mpv, pour garder une seule source de vérité |
| État temps réel | `tokio::sync::watch` : un client lent saute des valeurs sans jamais être en retard |

**Configuration fermée de mpv :** `config=no`, `load-scripts=no`, `ytdl=no`, `input-default-bindings=no`, `input-vo-keyboard=no`, `osc=no`, `access-references=no`, `load-unsafe-playlists=no`. mpv ne doit lire ni la configuration de l'utilisateur ni exécuter de scripts, et il ne doit jamais résoudre lui-même des URL venues d'une extension. `access-references=no` l'empêche de suivre les références d'un fichier local (`.m3u`, `.cue`, `.edl`, manifeste HLS), qui peuvent pointer vers des URL. Les options ajoutées au démarrage (`MpvOptions::extra`) se limitent à une liste autorisée (`ao`, `audio-device`, `audio-channels`, `audio-exclusive`, `audio-spdif`) : une liste d'interdits laisserait passer `scripts`, `include` ou `profile`. `load-scripts=no` ne couvre que le dossier `scripts/` : les scripts intégrés sont aussi coupés (`load-stats-overlay`, `load-console`, `load-auto-profiles`, et `load-select`, `load-commands`, `load-positioning` quand la version de mpv les connaît). Une cible de lecture (`PlayTarget`) n'est qu'un chemin absolu en UTF-8 ou une URL `http://127.0.0.1:<port>/…` de la passerelle. Son contenu est privé : ses constructeurs validants sont le seul moyen d'en créer une.

**Fil `mpv` (`crates/player-mpv`) :** `MpvEngine::start` vérifie que `LC_NUMERIC` vaut `C`, puis crée mpv sur le fil `mpv`. Ce fil n'a qu'un point d'attente, un canal qui reçoit les commandes et les réveils ; le callback de réveil de mpv ne fait que poster un message dans ce canal. Avant de libérer mpv, le fil retire le callback de réveil : libmpv2 7 libère la fermeture avant `mpv_destroy`, alors que les fils de mpv peuvent encore l'appeler. Les événements partent sur un `broadcast` ; la position est limitée à 4 par seconde, et envoyée exacte à la pause, après un déplacement et en fin de fichier. La position de reprise passe par la propriété `start` avant `loadfile`, car les options par fichier de `loadfile` ont changé de place en mpv 0.38 (Ubuntu 24.04 fournit la 0.37).

**Contraintes de l'API libmpv à respecter :**

- `LC_NUMERIC` doit valoir `C`, sinon `mpv_create` échoue (mpv 0.37 ; la 0.40 démarre quand même, la règle vaut pour toutes les versions). `setlocale` n'étant pas sûr entre fils, la locale est fixée en tête de `main`, avant tout fil, et `gtk::disable_setlocale` empêche GTK de la changer ([ADR-0011](docs/adr/0011-locale-du-processus.md)).
- Le contexte de rendu doit exister avant le chargement d'une vidéo, sinon mpv ouvre sa propre fenêtre. Il exige lui-même un contexte OpenGL actif. Le chargement (`PlayerCommand::Load`) attend donc le signal `realize` de la surface.
- Le contexte de rendu doit être libéré avant la destruction du cœur mpv.

**Surface vidéo (`crates/player-mpv/src/render.rs`, `src-tauri/src/video_surface.rs`) :** le moteur démarre dans `bootstrap.rs` et appartient à `PlaybackService`, gardé dans l'état Tauri : libérer sa dernière référence arrête le fil `mpv`. `MpvEngine::video_output` remet une seule fois un `VideoOutput` à la racine de composition. Tant qu'il existe sans moteur de rendu prêt, le fil `mpv` met `Load` en attente : la commande répond tout de suite, seul le dernier chargement est gardé, `Stop` l'annule. `realize` de la `GtkGLArea` crée le contexte de rendu (`VideoOutput::create_renderer`, contexte GL courant), ce qui libère le chargement en attente. Si le `VideoOutput` disparaît sans avoir dessiné, le chargement part quand même, sans image, avec un événement `Error`. Un chargement en attente qui échoue au moment de partir se termine par `EndFile` (raison `Error`), comme un fichier que mpv ne sait pas ouvrir. Le contexte de rendu est créé sur un second client mpv, ouvert par le fil `mpv` : le cœur vit tant que ce client existe, quel que soit l'ordre de libération du moteur et de la surface. `unrealize` libère le contexte de rendu, contexte GL courant. Le callback de mise à jour de mpv ne fait qu'appeler `Notify::notify_one` ; une tâche locale de la boucle GTK attend ce `Notify` et appelle `queue_render`. Cela remplace le `glib::MainContext::channel` déprécié du spike. La fenêtre est transparente ; tant qu'un fichier est ouvert et que sa vidéo est dessinée, l'état de lecture porte `video_active` et `ui/tv` passe en fond transparent. F11 (intercepté sur la fenêtre GTK) et la commande `toggle_fullscreen` basculent le plein écran.
- Le rendu ne doit jamais attendre un appel à l'API cliente, sous peine d'interblocage. D'où le fil `mpv` dédié et une boucle GTK qui ne fait que dessiner.

**`PlaybackService` (`crates/core/src/playback.rs`) :** `play(media_item_id)` choisit un fichier présent de l'œuvre (source la plus joignable d'abord, puis source et chemin), lit la santé de sa source dans le `SourceRegistry` sans appel réseau et refuse aussitôt une source `Unreachable` (`source_unreachable`). `locate` donne ensuite un chemin absolu pour une source locale, ou passe par le port `StreamGateway` pour un partage (cible `http://127.0.0.1`, ADR-0004). Pour un partage, `locate` ouvre le fichier et en mesure la taille (`PlaybackLocator::Gateway { entry, size }`), puis la passerelle ouvre une session (§5.3). Sans passerelle (`None`, dans les tests), un partage échoue avec `smb_playback_unavailable`, décidé d'après le type de la source lu en base, avant tout appel au fournisseur (C6) : mpv ne reçoit jamais `smb://`. L'état (`PlaybackState` : statut, œuvre, position, durée, volume, `video_active`, erreur) est publié par un `watch`, piloté par les événements du moteur dans `PlaybackService::run`. Chaque `PlayerCommand::Load` porte un `LoadId` choisi par le service ; le moteur le renvoie sur `FileLoaded` et `EndFile` (il associe l'identifiant d'entrée de playlist de mpv, reçu avec `start-file` et `end-file`, au `LoadId`). Le service ignore les événements d'un chargement remplacé par un `play` plus récent ou coupé par `stop`. L'interface le reçoit par `UiEvent::Playback`, la progression seule limitée à 4 par seconde, et le relit par la commande `get_playback_state` quand elle s'abonne en retard. Sans libmpv, les commandes échouent avec `player_unavailable`.

**Reprise et statut vu (`PlaybackService`) :** chaque changement d'état passe par `update`, qui décide des écritures ; une file ordonnée les applique hors de la boucle d'événements (tâche d'écriture de `run`), l'état n'attend jamais la base. La position de l'œuvre ouverte est enregistrée toutes les 10 s de lecture, mesurées par le port `Clock`, et aussitôt à la pause, à l'arrêt, au lancement d'une autre œuvre, sur une erreur du moteur et à la fermeture. Au-delà de 90 % de la durée connue, ou à la fin d'un fichier dont la durée est inconnue (`eof`), l'œuvre est marquée vue une seule fois par lecture et sa position est effacée : la lecture suivante repart du début. Une fin de fichier bien avant 90 % d'une durée connue (flux coupé, disque débranché, que mpv signale aussi par `eof`) enregistre la position au lieu de marquer l'œuvre vue (C6). Une position sous 10 s n'est pas écrite, pour qu'un coup d'œil au début n'efface pas l'endroit où l'on s'était arrêté. `play` reprend à la position enregistrée si `playback.auto_resume` est actif (lu à chaque lecture), sauf pour une piste de musique qui repart toujours du début, ignore une position sous 10 s ou au-delà de 90 %, et l'indique dans `PlaybackState::resume_from_ms`. Un fichier hors médiathèque (`play_file`) n'écrit rien. À la fermeture, `RunEvent::Exit` attend `shutdown`, qui enregistre la position courante et vide la file, au plus 3 s ; un arrêt brutal du processus perd au plus les 10 dernières secondes.

### 5.2 Affichage de la vidéo : le risque n°1

mpv ne peut pas dessiner dans un webview. Il faut composer nativement les deux. La session de développement étant sous Wayland, on écarte les solutions propres à X11 (`--wid`, fenêtres empilées). `tauri-plugin-libmpv` est aussi écarté : [son README](https://docs.rs/crate/tauri-plugin-libmpv/0.3.0/source/README.md) indique pour Linux « Window embedding is not working ».

```mermaid
flowchart LR
    subgraph A["Plan A : superposition"]
        direction TB
        A1["Webview transparent<br/>focus clavier, contrôles HTML"] --- A2["GtkGLArea<br/>rendu mpv"]
    end
    subgraph B["Plan B : bascule"]
        direction TB
        B1["GtkStack<br/>webview OU vidéo"] --- B2["Contrôles via l'OSD de mpv<br/>touches relayées par GTK"]
    end
    A -. "si le test échoue" .-> B
```

**Plan A, retenu si le test passe.** La racine de composition retire le webview du `default_vbox()` de la fenêtre et construit `GtkOverlay { GtkGLArea, WebView transparent }`. Ces API existent bien (`default_vbox`, `gtk_window`, `with_webview`), et le rendu mpv dans une `GtkGLArea` est une approche établie. En revanche, **je n'ai trouvé aucune source confirmant un WebKitGTK transparent par-dessus une `GtkGLArea`** : c'est une hypothèse.

**Plan A implémenté** (issue #57), seul : `compose_overlay` dans `src-tauri/src/video_surface.rs` est le seul endroit qui connaît le conteneur. Le plan B et son réglage de démarrage (proposition `OPEN_MOSAIK_VIDEO_PLAN` de l'ADR-0002) ne sont pas réalisés.

**Plan B, solution de repli.** Même `GtkGLArea`, mais un `GtkStack` affiche soit l'interface soit la vidéo. Pendant la lecture, le clavier est relayé par GTK et les informations passent par l'OSD de mpv. Le résultat est moins riche et moins accessible, mais ne dépend d'aucune composition. La télécommande reste entièrement fonctionnelle, et le code de rendu est réutilisé.

**Test de validation, à faire avant tout le reste** (une à deux journées) sur Wayland et X11, Intel/AMD et NVIDIA :

| Critère | Seuil |
|---|---|
| Contrôles HTML visibles et transparents sur une vidéo 1080p | Sans artefact |
| Focus clavier conservé dans le webview pendant la lecture | Oui |
| Images perdues avec l'overlay visible (`estimated-frame-number`, `frame-drop-count`) | < 1 % |
| Charge CPU avec décodage matériel, overlay visible | Mesurée, comparée au plan B |
| Basculer plein écran et revenir, dix fois | Sans plantage ni fuite GL |

Le résultat donne lieu à l'ADR-002. Tester aussi `WEBKIT_DISABLE_DMABUF_RENDERER=1` en cas d'écran noir sous NVIDIA.

### 5.3 Lecture depuis un partage SMB

On ne donne pas d'URL `smb://` à mpv : la prise en charge dépend de sa compilation, et les identifiants risqueraient de se retrouver dans les journaux. mpv lit `http://127.0.0.1:<port>/stream/<jeton>` :

- Passerelle axum dans `remote-api` (`LoopbackStreamGateway`), **sur un écouteur distinct, lié uniquement à `127.0.0.1`**, sur un port éphémère, jamais exposé sur le LAN.
- Jeton aléatoire à usage limité par session de lecture.
- Prise en charge de `Range`, indispensable au déplacement dans le fichier.

**Réalisation (#63, [ADR-0004](docs/adr/0004-client-smb-et-passerelle.md) §2) :**

- **Démarrage paresseux.** L'écouteur est lié au premier partage lu, pas au démarrage : aucun port n'est ouvert tant qu'on ne lit pas de partage. Si la liaison échoue, l'application démarre quand même ; seule cette lecture échoue avec `smb_playback_unavailable`, et la suivante réessaie.
- **Une session à la fois.** `open` tire 256 bits du générateur du système (`getrandom`), encodés en hexadécimal : `/stream/<64 caractères>`. Une nouvelle session révoque la précédente, `stop` ferme la session, un `play` annulé ne révoque que la sienne. Un jeton inconnu, révoqué ou mal formé reçoit le même `404` sans corps. Les flux encore ouverts d'une session révoquée s'arrêtent au bloc suivant. Au plus 4 réponses en cours par session (mpv en ouvre une seconde pendant un déplacement) ; au-delà, `503`.
- **HTTP.** `GET` et `HEAD`. `Content-Length` vient de la taille mesurée par `locate` (pas de celle du dernier scan, qui peut être périmée). `Accept-Ranges: bytes` sur toutes les réponses de la route. Une plage `a-b`, `a-` ou `-n` donne `206` et `Content-Range` ; une plage mal formée ou au-delà de la fin donne `416` avec `Content-Range: bytes */<taille>`. Une autre unité ou plusieurs plages sont ignorées (`200`, fichier entier). Le type de contenu suit l'extension, `application/octet-stream` sinon.
- **Lecture.** Un `read_at` par bloc de 1 MiB, lu seulement quand hyper peut écrire : un mpv en pause n'entraîne aucune lecture, et une réponse ne garde qu'un bloc en mémoire. Les lectures passent par le fournisseur gardé du `SourceRegistry` : un échec compte pour la santé de la source et le coupe-circuit. Une erreur en cours de flux coupe la réponse avant sa `Content-Length` : hyper ferme la connexion, mpv signale une erreur de lecture, l'état passe en erreur et la position de reprise est gardée.
- **Journaux.** Ni jeton, ni chemin de requête, ni adresse du partage : un échec de lecture n'est journalisé que par sa nature (« source injoignable », « délai dépassé »…). Un test le vérifie.

**Client SMB : la crate `smb` (Rust pur, asynchrone).** Elle est préférée à `pavao` pour une raison précise : [la documentation de `pavao`](https://docs.rs/pavao/latest/pavao/) indique que chaque opération de haut niveau tient un verrou global au processus, donc une requête lente bloque toutes les autres. Ici, un partage lent gèlerait la lecture en cours d'un autre partage et irait contre C6. `smb` évite aussi une dépendance système à `libsmbclient`.

Contrepartie : elle est plus jeune et moins documentée. Le test sur Samba sous Docker doit donc valider listage récursif, `read_at`, authentification NTLM et accès invité, ce dernier n'étant pas confirmé par sa documentation. En cas d'échec, `pavao` s'exécuterait dans un processus de travail dédié, ce qui confinerait son verrou. Le port `SourceProvider` limite le changement à `infra`.

## 6. Interface de salon

- **React 19 + TypeScript + Vite**, déjà en place. **Tailwind CSS 4** pour les styles des deux interfaces (voir [Styles](#styles-avec-tailwind)). TanStack Query pour le cache des données.
- **Navigation spatiale maison** (environ 200 lignes, testables). Elle déplace le **vrai focus DOM**, avec `tabindex` itinérant. Les bibliothèques à focus virtuel ne changent qu'un état React, alors qu'un lecteur d'écran suit le focus DOM.
- **Une seule source d'entrée.** Clavier et télécommande produisent le même événement `InputAction` (`up`, `down`, `left`, `right`, `ok`, `back`) :

```mermaid
flowchart LR
    Phone[Pavé du téléphone] --> Api[POST /api/v1/input] --> Input[InputService] --> Bridge[UiBridge] --> Handler
    Keyboard[Clavier du salon] --> Handler[Gestionnaire d'InputAction]
    Handler --> Focus[Gestionnaire de focus]
```

- **Thème indépendant du code.** `themes/default/theme.json`, validé par un JSON Schema publié (`themes/theme.schema.json`), appliqué comme variables CSS que Tailwind consomme. Le chargement vérifie le contraste (4,5:1) et refuse un thème non conforme. Le second thème à chaud (bonus) devient trivial.
- **Accessibilité testée tôt.** HTML sémantique, régions `aria-live`, test Orca dès les premiers écrans, car WebKitGTK et AT-SPI sont un sujet de risque. Le sujet autorise la synthèse vocale intégrée : `speech-dispatcher` derrière un port `Announcer` en repli si Orca ne suit pas. Les composants de base (`Button`, `Card`, `List`, `Dialog`, dans `ui/tv/src/components`) portent ces règles et sont testés avec axe. Toutes les annonces passent par `AnnouncerProvider`, seul point où brancher ce repli. Protocole d'écoute : [docs/test-orca.md](docs/test-orca.md).
- **Garde-fou C1.** Une règle ESLint interdit `<video>`, `<audio>` et `new Audio()`, ainsi que leur création par `createElement` (DOM ou React, quelle que soit la casse). Le job CI `Lint` l'applique, et `eslint.config.test.js` vérifie qu'elle tient dans les trois paquets d'interface.

### Styles avec Tailwind

Tailwind 4 s'intègre par `@tailwindcss/vite`, compatible avec Vite 8. Le sujet exige un thème « décrit dans un format documenté, indépendant du code de l'interface » : Tailwind ne doit donc pas devenir la source des couleurs. La chaîne est à sens unique :

```text
theme.json  →  variables CSS à l'exécution (--om-*)  →  @theme inline  →  classes (bg-surface, text-content)
```

```css
/* ui/shared/src/theme.css, importée par ui/tv et ui/remote */
@import "tailwindcss";
@source "../src";

@theme inline {
  --color-*: initial; /* retire la palette par défaut */
  --color-surface: var(--om-surface);
  --color-content: var(--om-content);
  --color-accent: var(--om-accent);
  --color-focus: var(--om-focus);
}
```

Règles à appliquer :

| Règle | Raison |
|---|---|
| Uniquement des couleurs sémantiques : la palette par défaut de Tailwind est désactivée par `--color-*: initial` dans `@theme` | Une classe `bg-blue-500` contournerait le thème et son contrôle de contraste |
| Sur la télé, l'indicateur de focus utilise `focus:` et non `focus-visible:` | Le focus déplacé par script depuis la télécommande n'active pas forcément `focus-visible`, or il doit toujours être très visible |
| Tailles de la télé définies dans une échelle propre (`--text-*`, `--spacing`), réglée pour 3 mètres | L'échelle par défaut de Tailwind vise un écran proche |
| Variantes de composants dans `ui/shared`, pas de classes construites par concaténation (`bg-${x}`) | Tailwind ne détecte que les noms de classes écrits en entier |
| `prettier-plugin-tailwindcss` et `eslint-plugin-better-tailwindcss` en CI | Ordre des classes stable, classes inconnues signalées |

**Navigateurs.** Tailwind 4 [exige Safari 16.4 et Chrome 111 au minimum](https://tailwindcss.com/docs/compatibility). La télécommande devient donc incompatible avec les iPhone restés sous une version antérieure d'iOS. Ce minimum doit figurer dans la documentation de la télécommande et la déclaration d'accessibilité. Côté télé, le risque est faible : la machine de développement sous Ubuntu 24.04 a WebKitGTK 2.52.6, une version récente. Le rendu reste à confirmer pendant le test vidéo (§5.2).

### Injection côté interface

La télé et le téléphone partagent des composants grâce à un fournisseur de client, équivalent de `State` côté TypeScript :

```tsx
// ui/shared : interface commune aux deux appareils, types générés depuis Rust par ts-rs
export interface ApiClient {
  sendInput(action: InputAction): Promise<void>;
}
// Opérations propres à la télé (réglages, secrets, événements UiBridge) : l'API de
// contrôle n'expose aucune route de paramètres (§9), le téléphone ne peut pas les fournir.
export interface TvApiClient extends ApiClient {
  getSettings(): Promise<SettingsSnapshot>;
  // …
}

// ui/tv : <TvApiProvider client={createTauriApiClient()}>  → useApi() et useTvApi()
// ui/remote : <ApiProvider client={createHttpApiClient()}> → useApi()
// tests : <TvApiProvider client={createFakeApiClient(snapshot)}>
```

Le fournisseur porte aussi le cache **TanStack Query** (un cache neuf par fournisseur, donc un par test). Une requête rejetée n'est pas relancée : le rejet est une `AppError` décidée par le serveur, la redemander donne la même réponse. Les secrets ne passent pas par `useMutation`, qui conserverait la valeur saisie dans son cache (C7). Seul `ui/tv/src/api/tauri.ts` peut importer `@tauri-apps/*`, ce qu'une règle ESLint impose.

Les erreurs ont un format commun, `{ code, message, field?, suggestion? }`. Les formulaires peuvent ainsi lier l'erreur au champ concerné et proposer une correction, comme l'exige le sujet. Côté interface, `toAppError` ramène tout rejet à ce format (Tauri rejette par une simple chaîne quand une commande ne peut pas s'exécuter). `errorField` rattache l'erreur au champ qu'elle nomme s'il est affiché, sinon au champ en cours de modification, pour qu'aucune erreur ne disparaisse. `FieldError` affiche le message puis la suggestion sous le champ, liés au contrôle par `aria-describedby`.

## 7. Extensions

### Runtime : JavaScript dans un processus isolé

| Option | Isolation des permissions | Pour un développeur externe | Décision |
|---|---|---|---|
| Exécutable libre + JSON-RPC | Aucune : il ouvre ses propres sockets | Tout langage | Rejetée, viole C2 |
| Plugin natif (`.so`) | Aucune, dans le processus | Compilation | Rejetée, viole C2 et C3 |
| WebAssembly (`wasmtime`) | Excellente | Chaîne de compilation à installer | Solide, mais tutoriel plus lourd |
| **QuickJS (`rquickjs`) dans un processus dédié** | Aucune capacité par défaut | Un fichier `.js`, sans outil | **Retenue** |

QuickJS ne fournit ni système de fichiers ni réseau : le code d'une extension ne voit que ce que l'hôte lui expose. Cela rend le tutoriel « de zéro à une extension fonctionnelle » très court. Le mécanisme (manifeste, cycle de vie, API, courtier, permissions) est bien conçu par le groupe : QuickJS n'est que l'interpréteur.

### Trois lignes de défense

```mermaid
flowchart LR
    subgraph P["ext-host (processus enfant)"]
        JS["Code de l'extension"] --> SDK["API exposée"]
        Sandbox["Landlock + seccomp<br/>rlimits, environnement vide"]
    end
    subgraph M["Processus principal"]
        Broker["Courtier<br/>vérifie chaque appel"]
        Super["Superviseur<br/>heartbeat, délais, kill"]
    end
    SDK -- "JSON-RPC stdio" --> Broker
    Broker -- "autorisé" --> Net["Réseau, médiathèque, stockage"]
    Super -. "SIGKILL" .-> P
```

1. **Le langage** : pas de capacité ambiante dans QuickJS, limite mémoire, interruption des boucles infinies.
2. **Le courtier, seule autorité** : même une extension qui échapperait à l'API n'obtient rien, car tout accès réel s'exécute dans le processus principal après vérification. C'est aussi ce que testent les tests de permissions.
3. **Le système** : après initialisation et avant d'évaluer le code, `ext-host` applique `no_new_privs`, Landlock et un filtre seccomp interdisant la création de sockets, puis `RLIMIT_AS` et `PR_SET_PDEATHSIG`. C'est une défense en profondeur contre une faille de l'interpréteur. Si le noyau ne prend pas en charge Landlock, l'état est journalisé et les deux premières lignes restent actives.

**Contrôle de l'URL de lecture.** Une URL renvoyée par une extension source n'est transmise à mpv que si son schéma est `http(s)` et son domaine figure dans ses permissions. Sans cela, une extension pourrait faire lire à mpv une adresse interne ou `file://`.

### Paquet et manifeste

Une extension est une archive `.omx` (zip) contenant `manifest.json`, `main.js`, et éventuellement une icône :

```json
{
  "id": "org.example.public-domain-films",
  "name": "Films du domaine public",
  "version": "1.0.0",
  "apiVersion": 1,
  "author": "Exemple",
  "description": "Catalogue de films libres de droits",
  "type": "source",
  "main": "main.js",
  "permissions": {
    "network": ["archive.org"],
    "sources.provide": true
  }
}
```

```js
// main.js
export function activate(host) {
  host.sources.register({
    id: "catalogue",
    name: "Domaine public",
    async *enumerate() { /* produit des entrées avec leurs métadonnées */ },
    async locate(entryId) { return { url: "https://archive.org/..." }; },
  });
}
```

| Permission | Accorde | API |
|---|---|---|
| `network: [domaines]` | Requêtes HTTPS vers ces domaines uniquement | `host.fetch` |
| `library.read` | Lecture du catalogue | `host.library.*` |
| `sources.provide` | Ajout d'une source de médias | `host.sources.register` |
| `home.widget` | Élément sur l'écran d'accueil | `host.home.registerWidget` |
| `storage` | Clé-valeur propre à l'extension, avec quota | `host.storage.*` |

**Les widgets sont déclaratifs.** Une extension renvoie du JSON (`{ type: "stat", label, value, icon }`) et le produit en assure le rendu avec ses propres composants. Une extension n'injecte jamais de HTML ni de JS dans le webview : cela contournerait toute l'isolation, et l'accessibilité ne serait plus garantie.

### Cycle de vie

```mermaid
stateDiagram-v2
    [*] --> Validated: fichier choisi, archive et manifeste valides
    Validated --> Rejected: permissions refusées
    Validated --> Enabled: permissions acceptées
    Rejected --> [*]
    Enabled --> Running: démarrage du processus, activate
    Running --> Disabled: désactivation par l'utilisateur
    Disabled --> Enabled: réactivation
    Running --> Crashed: sortie anormale ou blocage
    Crashed --> Running: redémarrage, 3 essais avec délai
    Crashed --> Faulted: essais épuisés, utilisateur informé
    Faulted --> Enabled: relance manuelle
    Disabled --> [*]: désinstallation
    Faulted --> [*]: désinstallation
```

- **Installation sans redémarrage** : extraction dans un dossier temporaire (avec protection contre le *zip slip* et limite de taille décompressée), validation, consentement, déplacement atomique dans `$XDG_DATA_HOME/open-mosaik/extensions/<id>/<version>/`, lancement à chaud.
- **Mise à jour** : toute permission nouvelle exige un nouveau consentement.
- **Supervision** : heartbeat toutes les 5 s, délai de 10 s par appel, taille maximale de message, journal `stderr` plafonné. En cas de dépassement : `SIGKILL`, notification à l'écran, et les médias de cette source apparaissent indisponibles sans être supprimés.
- **Empaquetage de l'hôte** : `ext-host` est un binaire séparé (`bundle.externalBin`), sans lien avec GTK ni WebKit.

### Livrés dans `extensions/`

- `public-domain-films` : source, catalogue Internet Archive.
- `weather-widget` : widget d'accueil, Open-Meteo, permission réseau limitée à un domaine.
- `fixtures/` : extensions hostiles pour les tests (plantage, boucle infinie, saturation mémoire, accès à un domaine non déclaré, URL `file://`).

## 8. API de contrôle et télécommande

### Écoute et transport

Serveur axum piloté par `RemoteServerService`. L'adresse d'écoute se règle dans les paramètres (`0.0.0.0:8420` par défaut) et peut changer à chaud (§9). Si le port est occupé, le serveur **ne choisit pas un autre port en silence**, car le réglage de l'utilisateur serait faux et son QR code imprévisible : l'application démarre quand même, et un message renvoie vers le réglage en proposant un port libre. La page React est embarquée via `rust-embed`.

**HTTP sans TLS, décision à connaître.** Un certificat auto-signé déclenche un avertissement bloquant à l'ouverture depuis le QR code et peut gêner les WebSockets sur mobile. Sans autorité reconnue sur un LAN, le choix retenu est HTTP, avec un cookie de session. **Limite assumée et à documenter :** un attaquant déjà présent sur le même réseau et capable d'écouter le trafic pourrait capter un jeton. Le sujet exige des échanges authentifiés, pas chiffrés. Cette limite figure dans l'ADR-006 et la documentation de sécurité.

Autre conséquence : la page n'est pas un contexte sécurisé. `crypto.subtle`, le Service Worker et l'API Presse-papiers n'y sont pas disponibles. La télécommande ne doit pas en dépendre.

### Appairage

```mermaid
sequenceDiagram
    actor U as Utilisateur
    participant TV as Écran de salon
    participant P as Téléphone
    participant A as API de contrôle
    participant S as PairingService

    U->>TV: Ouvre « Associer un téléphone »
    TV->>S: Demande de code
    S-->>TV: Code à 6 chiffres, 2 min, usage unique
    TV-->>U: QR code (URL seule) + code affiché
    U->>P: Scanne le QR code
    P->>A: GET /
    A-->>P: Page de la télécommande
    U->>P: Saisit le code
    P->>A: POST /api/v1/pair
    A->>S: Vérification (5 essais, puis code annulé)
    S-->>A: Jeton 256 bits, seule son empreinte est stockée
    A-->>P: Set-Cookie HttpOnly, SameSite=Strict
    P->>A: WebSocket /api/v1/events (cookie, contrôle d'Origin)
    A-->>P: Instantané d'état, puis événements
```

Le code n'est **pas** dans le QR code : celui-ci ne donne que l'URL, et la preuve de présence reste la lecture de l'écran. Un écran de réglages liste les appareils et permet de les révoquer. Le cookie convient aussi au WebSocket, car un navigateur ne peut pas y ajouter d'en-tête `Authorization`.

Toutes les routes sauf `GET /` et `POST /pair` exigent l'extracteur `PairedDevice`. Les requêtes modifiantes et le WebSocket vérifient `Origin`, et toutes les requêtes vérifient `Host`, contre le CSRF et le *DNS rebinding*. La liste des valeurs acceptées suit la configuration courante : interfaces locales et adresse publiée.

L'API de contrôle **n'expose aucune route de paramètres** (§9).

### Surface d'API (v1)

| Méthode et route | Rôle |
|---|---|
| `POST /api/v1/pair` | Échange du code contre une session |
| `POST /api/v1/input` | `up`, `down`, `left`, `right`, `ok`, `back` |
| `GET /api/v1/player` | État courant |
| `POST /api/v1/player/{play,pause,seek,volume,stop}` | Commandes de lecture |
| `POST /api/v1/player/load` | Lancer un média à l'écran |
| `GET /api/v1/movies`, `/series`, `/series/{id}`, `/albums`, `/albums/{id}` | Parcours |
| `GET /api/v1/search?q=` | Recherche |
| `GET /api/v1/artwork/{id}` | Images |
| `WS /api/v1/events` | `player.state`, `library.changed`, `source.health`, `extension.status` |

**Temps réel.** À chaque connexion ou reconnexion, le serveur envoie d'abord un instantané complet, puis les changements, limités à environ 1 par seconde pour la progression. Le client n'a rien à recoller après une coupure Wi-Fi ou une mise en veille du téléphone, situation courante sur iOS.

### Flux : lancer un film depuis le téléphone

```mermaid
sequenceDiagram
    participant P as Téléphone
    participant A as API axum
    participant B as PlaybackService
    participant R as SourceRegistry
    participant M as PlayerEngine (mpv)
    participant TV as Interface de salon

    P->>A: POST /player/load { mediaId }
    A->>B: load(mediaId)
    B->>R: locate(entry)
    alt Source injoignable
        R-->>B: Erreur
        B-->>A: AppError source_unreachable
        A-->>P: 503, message clair
    else Disponible
        R-->>B: PlaybackLocator
        B->>M: load(locator, position de reprise)
        B-->>A: Accepté
        A-->>P: 202
        M-->>B: État (fil mpv)
        B-->>TV: player.state via UiBridge
        B-->>P: player.state via WebSocket
    end
```

L'interface de salon et le téléphone sont de simples abonnés au même état. Une action lancée depuis l'un se répercute sur l'autre sans code particulier.

## 9. Configuration

Tout réglage utile à l'utilisateur se modifie depuis l'écran **Paramètres**, sans fichier à éditer et sans redémarrage. Les seuils et durées cités ailleurs dans ce document sont des **valeurs par défaut**. La décision détaillée (catalogue, priorités, secrets, invariants) est dans [ADR-0008](docs/adr/0008-configuration-a-chaud-et-invariants.md).

### Où vit chaque réglage

| Nature | Stockage | Écran | Exemple |
|---|---|---|---|
| Réglage simple | Table `setting`, validé par `SettingsService` | Généré depuis les descripteurs | Seuil « vu » |
| Secret | Trousseau via `SecretStore` | Champ en écriture seule | Clé TMDB, mot de passe SMB |
| Collection | Ses propres tables et son service | Écran dédié | Sources, appareils, extensions |
| Amorçage | Variable d'environnement ou argument | Aucun, affiché en lecture seule | Répertoire de données |

**Ordre de priorité :** variable d'environnement, puis valeur enregistrée, puis valeur par défaut. Les variables servent au développement et à la CI, et sont documentées dans `.env.example`. Un réglage imposé par l'environnement apparaît verrouillé dans l'écran, avec la raison affichée.

### Catalogue

| Section | Réglages |
|---|---|
| **Sources** | Dossiers locaux et partages SMB : ajouter, **tester la connexion**, modifier, supprimer, relancer un scan. Pour un partage : hôte, port, partage, chemin, domaine, utilisateur, mot de passe ou accès invité |
| **Télécommande** | Activée ou non, adresse d'écoute (`host`), `port`, adresse publiée dans le QR code, durée des sessions, durée et essais du code, appareils appairés et révocation |
| **Métadonnées** | Clé TMDB avec **test de la clé**, langue et région, contact MusicBrainz pour le `User-Agent`, fournisseurs actifs, seuil de confiance, mode hors ligne |
| **Médiathèque** | Scan au démarrage, intervalle du scan périodique, durée de grâce avant purge, délai réseau, parallélisme |
| **Lecture** | Langues audio et sous-titres préférées, reprise automatique, seuil « vu », épisode suivant et compte à rebours, volume initial, sortie audio, décodage matériel, taille du tampon réseau |
| **Interface** | Thème, langue, taille du texte, synthèse vocale, animations réduites |
| **Extensions** | Activer ou désactiver, voir et **retirer une permission**, limites de mémoire et de délai, essais de redémarrage |
| **Système** | Niveau de journalisation, emplacement des données (lecture seule), réinitialisation par section, attributions |

Un **assistant au premier lancement** présente les trois réglages qui comptent : ajouter une source, saisir une clé TMDB (facultatif), vérifier l'adresse de la télécommande. Il réutilise les mêmes formulaires et peut être passé.

### Réglages typés et diffusion à chaud

```rust
// crates/core/src/settings/service.rs
#[derive(Clone)]
pub struct SettingsService {
    repo: Arc<dyn SettingsRepository>,
    secrets: Arc<dyn SecretStore>,
    current: Arc<watch::Sender<Arc<Settings>>>,
}

impl SettingsService {
    pub async fn update(&self, patch: SettingsPatch) -> Result<Arc<Settings>, AppError>; // valide, persiste, diffuse
    pub fn view(&self) -> SettingsView; // lecture seule, pour l'injection
}
```

- **Injection d'une vue.** Les autres services reçoivent un `SettingsView` et ne peuvent donc ni écrire ni former de cycle. Ils lisent la valeur au moment de s'en servir, ou s'abonnent s'ils doivent réagir. En test, `SettingsView::fixed(settings)` suffit.
- **Écran généré.** Chaque réglage simple possède un descripteur `{ clé, type, défaut, bornes, unité, moment d'application }`, exporté en TypeScript par `ts-rs`. Ajouter un réglage ne demande pas d'écrire un formulaire. Les bornes sont vérifiées **côté Rust** : l'interface ne fait qu'en afficher le résultat.
- **Migrations.** Une valeur enregistrée invalide après une mise à jour revient à sa valeur par défaut, avec un message, et n'empêche jamais le démarrage.

| Moment d'application | Réglages |
|---|---|
| Immédiat | Thème, langue, seuils, clé TMDB, journalisation |
| Prochaine opération | Délai réseau, parallélisme, scan au démarrage, intervalle du scan périodique (`0` le désactive), durée de grâce avant purge : prochain scan |
| Prochaine lecture | Décodage matériel, tampon réseau, sortie audio |
| Avec vérification et retour arrière | Adresse d'écoute de la télécommande (ci-dessous) |

### Changer l'adresse de la télécommande

Ce réglage ne passe pas par `update()` : un `bind` peut échouer, et il ne faut enregistrer que ce qui fonctionne.

```mermaid
sequenceDiagram
    actor U as Utilisateur
    participant T as Paramètres
    participant R as RemoteServerService
    participant O as Ancien écouteur
    participant N as Nouvel écouteur
    participant S as SettingsService

    U->>T: Saisit host et port
    T->>R: reconfigure(host, port)
    alt Même port occupé par l'ancien écouteur
        R->>O: Arrêt
    end
    R->>N: bind(host, port)
    alt Échec
        N-->>R: Erreur
        R->>O: Rétablit l'écoute si elle a été arrêtée
        R-->>T: Erreur liée au champ, avec suggestion de port
    else Succès
        R->>S: Enregistre
        R->>O: Arrêt progressif s'il tourne encore
        R-->>T: Nouvelle URL et nouveau QR code
    end
```

Conséquences affichées avant de confirmer :

- Les téléphones connectés sont déconnectés. Ils doivent rescanner le QR code, et ils devront s'appairer à nouveau si l'hôte change, car le cookie est lié à l'hôte.
- `127.0.0.1` est accepté, avec l'avertissement que le téléphone ne pourra plus se connecter.
- L'**adresse publiée** est distincte de l'adresse d'écoute. Avec `0.0.0.0`, le produit propose les interfaces détectées, car une machine peut en avoir plusieurs et le QR code doit donner celle que le téléphone peut joindre.

### Secrets

- **Écriture seule.** L'interface ne reçoit que `{ configured: true }`. Une valeur enregistrée n'est jamais renvoyée, même à la télé : on la remplace ou on l'efface.
- **Sans trousseau,** l'enregistrement échoue avec un message explicite, comme pour les identifiants SMB (§4). Sur une machine sans Secret Service, `OPEN_MOSAIK_TMDB_API_KEY` reste possible, et le réglage apparaît alors verrouillé.
- **Test avant enregistrement.** `MetadataProvider::check` valide la clé TMDB et `SourceProvider::health` valide un partage. Un test sans réseau est signalé comme « non vérifié » et n'empêche pas d'enregistrer, puisque le produit doit rester utilisable hors ligne.

### Accès depuis le téléphone

La v1 n'expose pas les paramètres dans l'API de contrôle. Les échanges avec le téléphone ne sont pas chiffrés (§8) : y envoyer une clé ou un mot de passe SMB les ferait passer en clair sur le réseau. Un téléphone appairé peut néanmoins parcourir l'écran Paramètres de la télé avec le pavé directionnel. C'est une raison de plus pour que les secrets soient en écriture seule.

### Saisie sans clavier

L'interface se pilote aux flèches : saisir une clé TMDB ou une adresse exige donc un **clavier virtuel** dans `ui/tv`, accessible, avec des dispositions lettres, chiffres et symboles. Un clavier physique reste utilisable à tout moment.

### Ce qui reste volontairement non configurable

Ce sont des garanties de sécurité : les rendre réglables reviendrait à les supprimer.

| Invariant | Raison |
|---|---|
| Passerelle de flux liée à la boucle locale | Elle ne doit jamais être exposée au LAN |
| Appairage obligatoire | Exigence du sujet |
| Contrôle des permissions, bac à sable des extensions | Exigence du sujet |
| Configuration fermée de mpv | Empêche d'exécuter des scripts tiers |

Les réglages sensibles restent bornés : par exemple, le code d'appairage garde au moins 6 chiffres et un maximum de 10 essais, et les limites d'une extension ont un plafond.

## 10. Modèle de données

SQLite via `sqlx`, migrations versionnées, mode WAL, recherche FTS5. La séparation clé est celle entre **le fichier** (`media_file`, ce qui existe sur une source) et **l'œuvre** (`movie`, `episode`, `track`, ce qui est reconnu). Elle permet de corriger une reconnaissance sans toucher au fichier.

```mermaid
erDiagram
    SOURCE ||--o{ MEDIA_FILE : contient
    EXTENSION ||--o| SOURCE : fournit
    MEDIA_ITEM ||--o{ MEDIA_FILE : "lu depuis"
    MEDIA_ITEM ||--o| MOVIE : "est un"
    MEDIA_ITEM ||--o| EPISODE : "est un"
    MEDIA_ITEM ||--o| TRACK : "est un"
    SERIES ||--|{ SEASON : comporte
    SEASON ||--|{ EPISODE : comporte
    ARTIST ||--o{ ALBUM : publie
    ALBUM ||--|{ TRACK : comporte
    MEDIA_ITEM ||--o| PLAYBACK_PROGRESS : suit
    MEDIA_ITEM ||--o{ MATCH_CANDIDATE : propose

    SOURCE {
        text id PK
        text kind "local, smb, extension"
        text name
        text location
        text credential_ref "référence, jamais le secret"
        text extension_id FK "si kind = extension"
        int current_generation
    }
    MEDIA_FILE {
        text id PK
        text source_id FK
        text media_item_id FK
        text rel_path "unique par source"
        int size
        int mtime
        int generation
        int missing_since "null si présent"
    }
    MEDIA_ITEM {
        text id PK
        text kind "movie, episode, track"
        text title
        int duration_ms
        int match_locked "correction manuelle"
        real match_confidence
        int favorite
        int watched
    }
    MOVIE {
        text media_item_id PK
        int year
        int tmdb_id
        text overview
    }
    SERIES {
        text id PK
        text title
        int tmdb_id
    }
    EPISODE {
        text media_item_id PK
        text season_id FK
        int number
    }
    TRACK {
        text media_item_id PK
        text album_id FK
        int disc
        int number
    }
    PLAYBACK_PROGRESS {
        text media_item_id PK
        int position_ms
        int updated_at
    }
    EXTENSION {
        text id PK
        text version
        int enabled
        text granted_permissions "JSON"
        text status
    }
```

Autres tables : `artwork`, `person`/`credit` (casting), `genre`, `season`, `artist`, `album`, `match_candidate`, `enrichment_job`, `paired_device` (empreinte de jeton, `last_seen`), `setting`, `media_fts` (FTS5), `audio_tags`. Dictionnaire complet des champs, conventions et règles des migrations : [docs/technique/modele-de-donnees.md](docs/technique/modele-de-donnees.md).

## 11. Choix de stack

Versions constatées sur crates.io en novembre 2026. Elles seront fixées par `Cargo.lock` et `pnpm-lock.yaml`.

| Domaine | Choix | Justification | Écartés |
|---|---|---|---|
| Application | Tauri 2.12 | Demandé. Binaire léger, accès GTK natif pour composer la vidéo. | Electron : pas d'accès natif équivalent pour la vidéo, poids |
| Moteur | libmpv, `libmpv2` 7.x | API de rendu embarquable, formats et pistes couverts | GStreamer : plus d'assemblage ; VLC : intégration Linux moins directe |
| Interface | React 19, Vite | Déjà en place, composants partagés télé/téléphone | |
| Styles | Tailwind CSS 4 | Demandé. CSS statique sans moteur à l'exécution, compatible avec une CSP stricte ; les variables CSS gardent le thème indépendant du code | Tailwind 3 : seulement utile pour des navigateurs anciens, non requis ici |
| API | axum 0.8 | Tokio, WebSocket, extracteur `State` analogue à celui de Tauri | Serveur intégré à Tauri : inexistant pour le LAN |
| Base | SQLite, `sqlx` 0.9 | Un fichier, FTS5, migrations | ORM : inutile pour ce schéma |
| SMB | `smb` 0.12 | Rust pur, asynchrone, sans verrou global | `pavao` : verrou global (§5.3) |
| Tags audio | `lofty` | Rust pur, multi-format | |
| Extensions | `rquickjs`, `landlock`, seccomp | Voir §7 | WebAssembly |
| Secrets | `keyring` | Secret Service, standard Linux | Fichier chiffré : où mettre la clé ? |
| Types partagés | `ts-rs` | Un seul contrat pour IPC et HTTP | Écriture manuelle : dérive garantie |
| Paquet | `.deb`, AppImage | Produits par le bundler Tauri. Le `.deb` déclare `libmpv2` en dépendance. | Flatpak : le bac à sable complique libmpv et les sous-processus |

**Plateforme de référence :** Ubuntu 24.04. C'est sur elle que la CI compile et que la démonstration se déroule.

## 12. Sécurité

| Menace | Parade |
|---|---|
| Téléphone non autorisé | Appairage, jeton 256 bits, empreinte seule stockée, révocation |
| Force brute sur le code | 6 chiffres, 2 minutes, usage unique, 5 essais |
| Site web malveillant visant le LAN | `SameSite=Strict`, contrôle d'`Origin` |
| Écoute passive du LAN | **Non couverte par le chiffrement** : limite documentée (§8) |
| Extension malveillante | Trois lignes de défense (§7) |
| Archive piégée | Protection contre *zip slip* et bombes de décompression |
| XSS via métadonnées externes ou d'extension | Rendu React échappé, widgets déclaratifs, CSP stricte |
| Accès direct à la passerelle de flux | Boucle locale uniquement, jeton par session |
| Fuite de secrets | Trousseau, champs en écriture seule, `.env` ignoré par git, secrets GitHub, aucun secret dans les journaux |
| Réglage modifié pour affaiblir le produit | Invariants non configurables, bornes vérifiées côté Rust (§9) |
| Webview détourné | Capacités Tauri minimales, seules nos commandes exposées, aucun plugin `fs` ni `shell` |

## 13. Tests et CI

`pnpm test` lance tout, Rust et TypeScript, sans réseau.

Les tests contre un vrai Samba (`crates/infra/tests/smb_*.rs`) sont ignorés par défaut. Le job CI `SMB (Samba)` les lance contre le conteneur de `crates/infra/tests/samba`, qu'il arrête puis gèle (`docker stop`, `docker pause`) pendant qu'un scan parcourt le partage : le scan échoue sans marquer ni purger aucun fichier.

| Exigence du sujet | Niveau | Comment |
|---|---|---|
| Reconnaissance des noms de fichiers | Unitaire | Corpus en table, avec les noms difficiles de la démo |
| Scan incrémental | Service | Faux `SourceProvider` : ajout, modification, suppression, panne en plein parcours |
| Reprise de lecture | Service | `PlayerEngine` scripté + `Clock` manuelle |
| Cycle de vie et permissions des extensions | Intégration | Vrais processus `ext-host`, fixtures hostiles |
| API de contrôle et appairage | Intégration | Routeur axum avec `tower::oneshot`, sans port ouvert |
| API externes | Unitaire | Réponses enregistrées, aucun appel réel |
| Télécommande | Composant + E2E | Vitest + Testing Library + axe ; Playwright (Safari mobile et Chrome émulés) contre une API factice |
| SMB réel | Intégration, CI | Samba sous Docker, panne simulée en arrêtant le conteneur |
| Réglages | Service | Bornes, priorité environnement/base/défaut, valeur invalide après migration, secrets jamais renvoyés |
| Changement d'adresse à chaud | Intégration | Vrais sockets : port occupé, retour arrière, ancien écouteur fermé |

La force de la structure en crates apparaît ici : `core` et `remote-api` se testent sans GTK, WebKit ni libmpv.

```mermaid
flowchart LR
    PR[Pull request] --> Lint[fmt, clippy -D warnings,<br/>ESLint, Prettier, tsc]
    PR --> Test[pnpm test]
    PR --> Smb[Samba Docker<br/>panne simulée]
    PR --> Build[Build ui + tauri]
    Lint & Test & Smb & Build --> Gate{Vérifications requises}
    Gate --> Merge[Merge sur main]
    Merge --> Package[".deb + AppImage<br/>en artefacts"]
```

La branche `main` est protégée et ces vérifications sont requises. Le job `Package (.deb)` n'est pas requis : il construit le paquet en release, l'installe dans un conteneur `ubuntu:24.04` vierge (`apt install` doit résoudre `libmpv2` et WebKitGTK), vérifie `ldd` et lance l'application sous Xvfb, puis publie le `.deb` en artefact. L'AppImage reste à faire.

Les pipelines construisent `ui/remote` avant la compilation Rust, car `rust-embed` l'embarque. Un hook pre-commit lance le formatage et le lint, et les messages de commit suivent Conventional Commits.

## 14. Trajectoire par jalon

| Jalon | Priorités d'architecture |
|---|---|
| **Suivi 1** (début novembre) | Restructuration en workspace, DI et un service bout en bout, **test vidéo §5.2**, test SMB, ADR-001 à 006, CI |
| **Suivi 2** (début décembre) | `SettingsService` et clavier virtuel, écrans Sources et Métadonnées, scan, reconnaissance, enrichissement, lecture avec reprise, `.deb` produit par la CI |
| **Suivi 3** (début janvier) | API, appairage, télécommande et son changement d'adresse à chaud, système d'extensions et bac à sable, charte graphique |
| **Suivi 4** (début février) | Deux extensions, thème, audit d'accessibilité, documentation complète, gel fonctionnel |
| **Soutenance** (mi-février) | Répétition en conditions : réseau réel, partage de connexion de secours, installation d'extension en direct, parcours Orca |

Le suivi 1 tombe maintenant : le test vidéo et le test SMB sont à lancer immédiatement, car leurs résultats peuvent changer deux ADR.

### ADR à rédiger dans `docs/adr/`

| ADR | Décision |
|---|---|
| 001 | Tauri et séparation en crates |
| 002 | Composition vidéo : superposition ou bascule, selon le test |
| 003 | DI par constructeur, services clonables, `State` en frontière |
| 004 | Client SMB et passerelle de flux locale |
| 005 | Extensions : QuickJS, processus séparé, courtier |
| 006 | HTTP sans TLS sur le LAN, avec limite documentée |
| 007 | Widgets déclaratifs |
| [008](docs/adr/0008-configuration-a-chaud-et-invariants.md) | Configuration à chaud, secrets en écriture seule, invariants non configurables |
| [009](docs/adr/0009-persistance-dans-om-repo.md) | Persistance SQLite dans la crate `om-repo`, faux et suite de contrat communs |
| [010](docs/adr/0010-identifiants-des-sources.md) | Identifiants des sources : port `CredentialStore` séparé de `SecretStore` |
| [011](docs/adr/0011-locale-du-processus.md) | `LC_NUMERIC=C` fixé en tête de `main`, avant tout fil (remplace la règle 1 de l'ADR-002) |

## 15. Écarts avec le scaffold actuel

| Fichier | Actuel | À faire |
|---|---|---|
| `src-tauri/Cargo.toml` | `panic = "abort"` en release | **Retirer** : une panique dans une tâche de fond tuerait le media center, au lieu de rester confinée à cette tâche |
| `src-tauri/tauri.conf.json` | `csp: null` | CSP stricte, sans `unsafe-inline` pour les scripts |
| `src-tauri/tauri.conf.json` | Fenêtre 800×600 créée automatiquement | `create: false`, création dans `setup`, plein écran, sans décoration |
| `src-tauri/src/lib.rs` | `UserService` et `greet` d'essai | À supprimer au profit de `bootstrap.rs` |
| `tauri-plugin-opener` | Présent | À retirer si inutile, conformément au principe de capacités minimales |
| `src/` | Application modèle | Déplacer vers `ui/tv`, `pnpm-workspace.yaml` |

## 16. Niveau de certitude

**Vérifié dans la documentation ou le registre :** contraintes de `State` et `Result` pour les commandes asynchrones ; existence de `default_vbox`, `gtk_window` et `PlatformWebview::inner` ; absence de prise en charge de l'embarquement Linux par `tauri-plugin-libmpv` ; verrou global de `pavao` ; lecture par `read_at` de `smb` ; exigence `LC_NUMERIC=C`, ordre de création et risque d'interblocage du rendu mpv ; versions des crates.

**Hypothèses testées par l'EPIC 02** (résultats dans `docs/spikes/`) :

- WebKitGTK transparent au-dessus d'une `GtkGLArea` (§5.2) : **validé sur AMD**, Wayland et XWayland. Plan A retenu, plan B en repli ([ADR-002](docs/adr/0002-composition-video.md), [spike 2.1](docs/spikes/2.1-composition-video.md)). Plan A implémenté dans l'application (#57) ; l'affichage à l'écran, le clavier physique et la souris restent à confirmer à la main, comme Intel, NVIDIA et une session X11 native.
- Listage récursif, `read_at`, NTLM et accès invité avec la crate `smb` (§5.3) : **validé**, avec des garde-fous : délai externe obligatoire, client recréé après une erreur réseau, invité via `/GUEST` ([ADR-004](docs/adr/0004-client-smb-et-passerelle.md), [spike 2.3](docs/spikes/2.3-smb.md)).
- Orca sur l'interface WebKitGTK (§6) : **partiel**. Rôles, noms et focus sont exposés, mais aucune région `aria-live` n'émet d'événement AT-SPI. Le port `Announcer` (speech-dispatcher) est probablement nécessaire. À confirmer à l'écoute ([spike 2.5](docs/spikes/2.5-orca.md)).
- Compatibilité de QuickJS avec seccomp et Landlock après initialisation (§7) : **validé**. Le repli sans Landlock est journalisé ([spike 2.7](docs/spikes/2.7-quickjs-sandbox.md)).
- Disponibilité du Secret Service sur la machine de salon (§9) : **mesuré**. Trousseau absent ou verrouillé : échec explicite et rapide. Repli `OPEN_MOSAIK_TMDB_API_KEY`. Le cas réel de la connexion automatique reste à confirmer à la main ([spike 2.6](docs/spikes/2.6-secret-service.md)).

**Hypothèses restant à valider par un test :**

- Inclusion de libmpv et de ses dépendances dans l'AppImage (§11).

**Décisions à confirmer par le binôme :**

- **Nom du produit :** « Open Mosaik » est repris du scaffold (`open-mosaik`). Vérifier qu'il n'imite aucune marque avant de produire la charte.
- **HTTP sans TLS sur le LAN :** c'est la décision de sécurité la plus discutable, à défendre en soutenance (ADR-006).
