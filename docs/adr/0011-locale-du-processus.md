# ADR 0011 : Locale du processus fixée au début de `main`, avant tout fil

- **Statut :** Proposé
- **Date :** 2026-12-12
- **Références :** `ARCHITECTURE.md` §1 (C1), §5.1 ; remplace la règle 1 de l'[ADR-0002](0002-composition-video.md) ; issue #56 (moteur de lecture libmpv)

## Contexte

C1 impose libmpv pour toute lecture. `mpv_create` exige `LC_NUMERIC=C` : mpv 0.37 (Ubuntu 24.04) refuse de démarrer sinon, la 0.40 démarre quand même (§5.1). GTK appelle `setlocale(LC_ALL, "")` dans `gtk_init`, ce qui reprend la locale de l'utilisateur (`fr_FR` écrit `0,5`).

La règle 1 de l'ADR-0002 demande de rétablir `LC_NUMERIC=C` **après** l'initialisation de GTK. Le spike 2.1 la suivait dans un programme mono-fil. Dans l'application, `gtk_init` est appelé par Tauri (tao) à la création de la boucle d'événements. Au moment du `setup`, le runtime tokio et les fils de WebKit existent déjà. Or `setlocale` n'est pas sûr entre fils : il libère et remplace les données de locale qu'un autre fil peut lire au même moment (`strtod`, `printf`). C'est une course de données, donc un comportement indéfini.

Aucun plantage n'a été observé. Le risque vient de la spécification de `setlocale`, pas d'une mesure.

## Décision

1. La première instruction de `main` (`src-tauri/src/main.rs`) appelle `player_mpv::init_process_locale()`. Cette fonction exécute `setlocale(LC_ALL, "")`, ce que GTK aurait fait, puis `setlocale(LC_NUMERIC, "C")`. Elle est `unsafe` : son contrat exige qu'aucun autre fil n'existe.
2. `main` appelle ensuite `gtk::disable_setlocale()`, pour que `gtk_init` ne réécrase pas la locale.
3. `MpvEngine::start` n'appelle plus jamais `setlocale` pour modifier la locale. Il vérifie seulement la valeur (`player_mpv::check_c_numeric`) et échoue avec `StartError::Locale` si elle ne vaut pas `C`.
4. Aucun autre code du projet n'appelle `setlocale` avec un argument non nul.

Contrôle : la règle 3 est couverte par `crates/player-mpv/tests/locale.rs`. Ce test vérifie que le démarrage refuse une locale `C.UTF-8` sans la modifier, puis qu'il réussit après `init_process_locale`. Les règles 1, 2 et 4 se contrôlent par revue.

## Alternatives écartées

- **Garder la règle 1 (`setlocale` dans `MpvEngine::start`, appelé depuis `setup`).** Course de données avec les fils tokio et WebKit déjà lancés.
- **Poser `LC_NUMERIC=C` au début de `main` sans désactiver le `setlocale` de GTK.** `gtk_init` rappelle `setlocale(LC_ALL, "")` et rétablit la locale numérique de l'utilisateur.
- **Locale propre au fil `mpv` (`uselocale`).** mpv 0.37 vérifie la locale globale dans `mpv_create`, et ses propres fils n'héritent pas d'une locale de fil.
- **Processus entier en locale `C`, sans `setlocale(LC_ALL, "")`.** Les textes natifs de GTK ne suivraient plus la langue de l'utilisateur.

## Conséquences

### Positives

- Plus aucun appel à `setlocale` une fois des fils lancés.
- Le démarrage du moteur se contente d'une vérification et donne une erreur explicite.

### Négatives et compromis

- `src-tauri` dépend directement de `gtk` 0.18 (Linux uniquement). La crate est déjà tirée par Tauri, sans nouvelle version dans `Cargo.lock`.
- `LC_NUMERIC=C` vaut pour tout le processus, GTK compris. L'interface est web et n'affiche pas de nombres formatés par GTK.

### Risques et suivi

- **Hypothèse :** Tauri n'initialise GTK qu'à la création de la boucle d'événements, après le début de `main`. Si ce n'était pas le cas, `gtk::disable_setlocale` paniquerait au démarrage, ce qui rendrait l'erreur visible tout de suite.
- À vérifier quand l'issue #57 branchera `MpvEngine` dans `bootstrap.rs` : lancer l'application avec `LANG=fr_FR.UTF-8` et contrôler que `MpvEngine::start` réussit.
- Une bibliothèque chargée plus tard qui appellerait `setlocale` casserait la règle 4. `check_c_numeric` ne le détecte qu'au démarrage du moteur.
