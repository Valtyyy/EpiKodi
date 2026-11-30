# Test Orca des premiers écrans (issue #33)

Écoute manuelle d'Orca sur l'application réelle : assistant de démarrage, écran de réglages et dialogue du clavier virtuel. Les tests automatiques (Testing Library + axe) vérifient le DOM, pas ce qu'Orca dit. Le [spike 2.5](spikes/2.5-orca.md) a montré que WebKitGTK n'émet aucun événement AT-SPI pour les régions `aria-live` : ce test tranche la question sur l'interface réelle.

Statut : **à jouer**. Personne n'a encore écouté. Remplir la colonne « Entendu ? » (oui / non, délai approximatif, remarque).

## Préalables

1. Sortie audio vérifiée : `spd-say "test"`.
2. Base de réglages neuve pour voir l'assistant : lancer avec un dossier de données vide, ou remettre `first_run_completed` à `false`.
3. `pnpm tauri dev`, puis `orca` dans un autre terminal. Si Orca refuse de démarrer, noter la valeur de `gsettings get org.gnome.desktop.interface toolkit-accessibility` avant toute modification.
4. Noter les versions : Orca (`orca --version`), WebKitGTK (`pkg-config --modversion webkit2gtk-4.1`), session (`echo $XDG_SESSION_TYPE`).

## Points à vérifier

| # | Écran | Action | Annonce attendue | Entendu ? |
|---|---|---|---|---|
| a | Assistant | Ouverture | « Étape 1 sur 3 : Ajouter une source, titre niveau 1 » | |
| b | Assistant | Flèche bas | « Passer cette étape, bouton » | |
| c | Assistant | Flèche droite, Entrée sur « Suivant » | « Étape 2 sur 3 : Clé TMDB… » | |
| d | Assistant | Entrée sur « Saisir Clé API TMDB » | « Clé API TMDB, boîte de dialogue », puis la touche focalisée | |
| e | Clavier | Taper une lettre au clavier physique | « caractère saisi » (jamais la lettre : champ secret) | |
| f | Clavier | Touche « Maj » | « Majuscules activées » | |
| g | Clavier | Lecture en mode navigation d'Orca (Insert + flèches) | Seul le dialogue est lu, pas l'assistant derrière (`aria-modal`) | |
| h | Clavier | « Valider » | Focus rendu à « Remplacer Clé API TMDB », puis « Clé API TMDB enregistrée » | |
| i | Clavier | Rouvrir, puis Échap | Dialogue fermé, focus rendu au bouton d'ouverture | |
| j | Assistant | « Passer l'assistant » | Titre « Réglages » ou premier champ | |
| k | Réglages | Flèches haut / bas | Nom, valeur, rôle (« interrupteur », « bouton fléché ») et description de chaque champ | |
| l | Réglages | Entrée sur « Barre de titre » | « Barre de titre enregistré » | |
| m | Réglages | Valeur hors bornes sur un champ numérique | Message d'erreur lu, lié au champ | |
| n | Réglages | Champ verrouillé | « Verrouillé » et la raison | |

Les points e, f, h, l et m passent par les régions `aria-live` (`AnnouncerProvider`). Les autres passent par le focus et les rôles, que le spike a vus transmis à AT-SPI.

## Décision

- **e, f, h, l, m entendus** : les régions `aria-live` suffisent, le repli reste inutile.
- **Non entendus, le reste entendu** : confirme le spike 2.5. Brancher le repli `speech-dispatcher` derrière le port `Announcer` (ARCHITECTURE.md §6). Côté interface, il se branche en un seul point, `ui/tv/src/components/Announcer.tsx` : toutes les annonces y passent.
- **g non conforme** (l'arrière-plan reste lisible) : rendre l'arrière-plan `inert` pendant un dialogue.

## Résultats

| Date | Testeur | Versions | Points non conformes | Suite donnée |
|---|---|---|---|---|
| | | | | |
