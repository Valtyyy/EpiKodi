---
name: Open Mosaik (interface TV)
description: L'étagère de vidéo du foyer, lisible à 3 mètres et pilotable à la télécommande, au clavier ou à la souris.
colors:
  surface: "#1a1714"
  surface-raised: "#2b2520"
  content: "#f0ebe3"
  content-muted: "#b3aa9e"
  accent: "#8cc7b1"
  accent-content: "#0f241d"
  focus: "#f0ebe3"
  danger: "#ff9a8a"
typography:
  display:
    fontFamily: "Albert Sans Variable, Albert Sans, system-ui, sans-serif"
    fontSize: "4rem"
    fontWeight: 800
    lineHeight: 1.02
    letterSpacing: "-0.025em"
  headline:
    fontFamily: "Albert Sans Variable, Albert Sans, system-ui, sans-serif"
    fontSize: "3rem"
    fontWeight: 700
    lineHeight: 1.25
    letterSpacing: "-0.025em"
  title:
    fontFamily: "Albert Sans Variable, Albert Sans, system-ui, sans-serif"
    fontSize: "2rem"
    fontWeight: 700
    letterSpacing: "-0.025em"
  body:
    fontFamily: "Albert Sans Variable, Albert Sans, system-ui, sans-serif"
    fontSize: "1.5rem"
    fontWeight: 400
    lineHeight: 1.5
  control:
    fontFamily: "Albert Sans Variable, Albert Sans, system-ui, sans-serif"
    fontSize: "1.5rem"
    fontWeight: 600
  label:
    fontFamily: "Albert Sans Variable, Albert Sans, system-ui, sans-serif"
    fontSize: "1.25rem"
    fontWeight: 600
    lineHeight: 1.375
rounded:
  card: "0.75rem"
  panel: "1rem"
  pill: "9999px"
spacing:
  unit: "0.375rem"
  ledge: "1.125rem"
  caption: "1.5rem"
  shelf-gap: "2.25rem"
  page-gap: "3rem"
  gutter: "4.5rem"
components:
  button-control:
    backgroundColor: "{colors.surface-raised}"
    textColor: "{colors.content}"
    typography: "{typography.control}"
    rounded: "{rounded.pill}"
    padding: "1.125rem 2.625rem"
    height: "6rem"
  button-control-focus:
    backgroundColor: "{colors.content}"
    textColor: "{colors.surface}"
  button-primary:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.accent-content}"
    typography: "{typography.control}"
    rounded: "{rounded.pill}"
    padding: "1.125rem 2.625rem"
    height: "6rem"
  tab:
    textColor: "{colors.content-muted}"
    typography: "{typography.control}"
    rounded: "{rounded.pill}"
    padding: "0.5625rem 1.875rem"
    height: "4.5rem"
  tab-focus:
    backgroundColor: "{colors.content}"
    textColor: "{colors.surface}"
  tab-bar:
    backgroundColor: "{colors.surface-raised}"
    rounded: "{rounded.pill}"
    padding: "0.5625rem"
  card-poster:
    backgroundColor: "{colors.surface-raised}"
    textColor: "{colors.content-muted}"
    typography: "{typography.label}"
    rounded: "{rounded.card}"
    width: "15rem"
  card-square:
    backgroundColor: "{colors.surface-raised}"
    textColor: "{colors.content-muted}"
    typography: "{typography.label}"
    rounded: "{rounded.card}"
    width: "18rem"
  card-wide:
    backgroundColor: "{colors.surface-raised}"
    textColor: "{colors.content-muted}"
    typography: "{typography.label}"
    rounded: "{rounded.card}"
    width: "24rem"
  card-badge:
    backgroundColor: "{colors.content}"
    textColor: "{colors.surface}"
    typography: "{typography.label}"
    rounded: "{rounded.pill}"
    padding: "0.375rem 1.125rem"
  shelf-ledge:
    backgroundColor: "{colors.surface-raised}"
    height: "{spacing.ledge}"
  billboard:
    backgroundColor: "{colors.surface-raised}"
    textColor: "{colors.content}"
    rounded: "{rounded.panel}"
    padding: "3rem"
    height: "23rem"
  list-row:
    backgroundColor: "{colors.surface-raised}"
    textColor: "{colors.content}"
    rounded: "{rounded.card}"
    padding: "1.875rem"
  list-row-focus:
    backgroundColor: "{colors.content}"
    textColor: "{colors.surface}"
---

# Design System: Open Mosaik (interface TV)

## Overview

**Creative North Star: "L'Étagère"**

La bibliothèque est l'étagère du foyer : les œuvres se tiennent debout sur des rebords qui courent d'un bord à l'autre de l'écran, et celle que l'on vise est tirée vers soi (soulevée, cerclée de papier, ombre portée sur le rebord). Rien ne flotte dans un dégradé sombre : le fond est un graphite chaud et mat, les rebords sont une bande pleine d'un ton plus clair, le texte a la couleur d'un papier mat. Une seule couleur vive, la sauge, est réservée à l'action pour laquelle l'écran existe et à la progression de lecture.

Le même rendu sert la télé du salon (lue à 3 mètres, pilotée à la télécommande) et une fenêtre de bureau (souris et clavier) : toute la composition est en `rem`, et la taille racine suit la largeur de la fenêtre, si bien que le bureau montre la même mise en page, plus petite. Les écrans de gestion (Sources, Réglages, assistant) restent dans le même monde : mêmes pilules, mêmes rebords, mesure de lecture plafonnée.

Refus confirmés : un clone de Netflix (page sombre à dégradés flottants, rouge de marque, rangées sans sol), et un rendu « trop artistique, peu lisible ». Netflix reste la référence d'usage (affiche, rangées, reprise), pas d'identité visuelle.

**Key Characteristics:**
- Rangées d'œuvres posées sur un rebord plein, pleine largeur.
- Focus en négatif : le contrôle focalisé se remplit de papier, le texte passe en graphite.
- Une seule pilule sauge par écran.
- Couleurs uniquement par rôles sémantiques, chargés à l'exécution depuis `theme.json`.
- Échelle 10-foot : aucune taille de texte sous `text-tv-sm`.

## Colors

Une palette mate et chaude, presque monochrome, où la seule couleur saturée porte l'action principale.

Les couleurs ne sont **que des rôles**. Les valeurs ci-dessus sont celles du thème par défaut (`themes/default/theme.json`) ; elles sont validées par JSON Schema puis par un contrôle de contraste 4,5:1 au chargement, exposées en `--om-<rôle>` par `applyTheme()`, puis en couleurs Tailwind par `ui/shared/src/theme.css` (`bg-surface`, `text-content`…). Un autre thème change toutes ces valeurs sans toucher au code.

### Primary
- **Sauge** (`accent`, #8cc7b1) : remplissage de la pilule d'action principale (« Reprendre », « Lecture », « Ajouter une source ») et barre de progression de reprise. Rien d'autre.
- **Encre de sauge** (`accent-content`, #0f241d) : texte et icône posés sur la sauge.

### Neutral
- **Graphite de noyer** (`surface`, #1a1714) : fond de l'écran et des dialogues plein écran ; texte d'un contrôle focalisé.
- **Rebord** (`surface-raised`, #2b2520) : rebords d'étagère, fond des pilules au repos, de la barre d'onglets, de l'affiche (billboard), des lignes de liste et des emplacements d'image vides.
- **Papier mat** (`content`, #f0ebe3) : texte principal ; remplissage d'un contrôle focalisé ; fond du badge (« À vérifier »).
- **Gris chaud** (`content-muted`, #b3aa9e) : légendes de cartes au repos, métadonnées, onglets non sélectionnés, textes d'état.
- **Anneau** (`focus`, #f0ebe3) : contour de 4 px décalé de 4 px autour de l'élément focalisé.

### Tertiary
- **Corail** (`danger`, #ff9a8a) : messages d'erreur et cadre des avertissements de réglages.

### Named Rules
**The Roles Only Rule.** Le code n'écrit jamais une couleur brute (hex, `rgb()`, palette Tailwind) : seulement un rôle, éventuellement avec une opacité (`bg-content/15`). Un nouveau besoin de couleur passe par un nouveau rôle dans `themes/theme.schema.json`.

**The One Sage Rule.** Un écran a au plus une pilule sauge ; la sauge ne sert ni au focus, ni à la sélection, ni à la décoration.

**The Paper Focus Rule.** Le focus est dessiné en papier (`content` / `focus`), jamais en accent : l'élément focalisé se lit à 3 mètres même sans l'anneau.

## Typography

**Display / Body Font:** Albert Sans Variable (repli `system-ui`, `sans-serif`), embarquée via `@fontsource-variable/albert-sans` : l'interface ne charge jamais de police par le réseau. Une grotesque nette et ouverte, une seule famille pour tout, la hiérarchie vient de la taille et de la graisse.

L'échelle Tailwind par défaut est supprimée (`--text-*: initial`) : seules existent `text-tv-sm` (1.25rem), `text-tv-md` (1.5rem), `text-tv-lg` (2rem), `text-tv-xl` (3rem) et `text-tv-display` (4rem). Le corps de page est en `text-tv-md`.

### Hierarchy
- **Display** (800, 4rem, 1.02, -0.025em) : titre de l'œuvre sur l'affiche d'accueil, deux lignes au plus, `text-balance`.
- **Headline** (700, 3rem, 1.25, -0.025em) : titre de page (`pageTitleClass`), titre de la bibliothèque vide.
- **Title** (700, 2rem, -0.025em) : titre d'étagère et de section (`sectionTitleClass`), suivi en option d'un détail en Label medium muet (« 3 en cours »).
- **Body** (400, 1.5rem, 1.5) : texte courant, synopsis (deux lignes, mesure 40ch), états et erreurs.
- **Control** (600, 1.5rem) : libellés des pilules et des onglets.
- **Label** (600, 1.25rem, 1.375) : légendes de cartes (deux lignes), sous-titres, badges.

### Named Rules
**The Twenty Pixel Floor Rule.** Aucun texte sous `text-tv-sm` ; aucune classe `text-xs`…`text-9xl` n'existe, une taille arbitraire plus petite est interdite.

## Layout

- **Taille racine fluide** : `html { font-size: clamp(11px, 100vw / 106.67, 28px) }`, soit 18 px à 1920 px de large. Toute la mise en page est en `rem` ; la taille de texte se pose sur `<body>`, jamais sur `<html>`.
- **Unité d'espacement** : `--spacing: 0.375rem` (Tailwind ×1,5), donc `p-8` = 3rem.
- **Cadre de page** : pleine largeur avec une seule gouttière (`GUTTER`, `px-12` = 4.5rem) ; colonne verticale `gap-8` (3rem) ; l'accueil en `gap-6`.
- **Étagères** : rangée horizontale `gap-6` (2.25rem) qui défile sous le focus ou la souris, barre de défilement masquée (`no-scrollbar`), marge haute `pt-5` réservée à la carte soulevée et marge latérale `scroll-px-12` pour que l'anneau ne soit jamais rogné. Le rebord court d'un bord à l'autre de l'écran, juste sous l'image.
- **Largeurs de cartes** : affiche 2:3 de 15rem, pochette carrée de 18rem, image 16:9 de 24rem (« Reprendre ») ; en grille, les cartes deviennent fluides et leurs rebords se rejoignent d'une cellule à l'autre.
- **Formulaires** (Sources, Réglages) : mesure plafonnée à `max-w-5xl` depuis la gouttière gauche.
- **En-tête** : nom de l'app à gauche, barre d'onglets de navigation (Accueil, Films, Séries, Musique) en pilule groupée, outils (Sources, Réglages) poussés à droite.

## Elevation & Depth

Le monde est plat et tonal : deux niveaux (`surface`, `surface-raised`) et des voiles de `content` en opacité pour le survol. Les ombres n'existent que pour un objet tiré hors de l'étagère.

**Shadow Vocabulary**
- `0 28px 32px -18px rgb(0 0 0 / 0.85)` : ombre portée sur le rebord par la carte focalisée, avec une montée de 0.75rem (`-translate-y-3`).
- `0 24px 40px -16px rgb(0 0 0 / 0.7)` : affiche ou pochette posée en avant sur un panneau (affiche d'accueil, détail de série, détail d'album).

Le voile de l'affiche d'accueil (`surface-raised` plein jusqu'à 35 %, à 85 % vers 55 %, puis transparent) existe pour la lisibilité du texte sur l'image de fond, pas comme effet.

### Named Rules
**The Lifted Work Rule.** Seule l'œuvre visée quitte l'étagère : montée, anneau papier, ombre sur le rebord. Aucun autre élément ne porte d'ombre au repos.

## Shapes

- **Cartes** (`rounded-card`, 0.75rem) : images d'affiche, de pochette et de vignette ; lignes de liste ; cadre d'avertissement.
- **Panneaux** (`rounded-panel`, 1rem) : affiche d'accueil, en-têtes de détail, carte de source.
- **Pilules** (`rounded-full`) : boutons, onglets, badges, flèches de défilement, barre de progression.
- **Rebord** : bande droite, sans arrondi, de 1.125rem ; repris en bordure basse de 0.75rem sous les titres de section des Réglages et en cadre de 4px `surface-raised` autour d'une source.
- **Icônes** : SVG dessinés maison sur une grille 24, trait 2.5 arrondi, en `currentColor`, toujours décoratives (`aria-hidden`).

## Components

### Buttons
Des pilules épaisses, lisibles de loin, qui passent en négatif au focus.
- **Control** (`controlClass`) : `surface-raised`, texte `content`, hauteur minimale 6rem, `px-7 py-3`. Survol : voile `content/15`. Focus : fond `content`, texte `surface`, anneau `focus` 4px décalé de 4px. Indisponible : `aria-disabled` (reste focalisable), opacité 70 %.
- **Primary** (`primaryClass`) : fond `accent`, texte `accent-content`, icône lecture à gauche. Survol : `brightness-110`. Une par écran.
- **Ghost** (`ghostClass`) : action secondaire sur un panneau `surface-raised` ; voile `content/12`, survol `content/20`, focus en négatif.
- **Toggle** (`toggleClass`) : pilule maintenue (mode, saison) via `aria-pressed`, voile `content/25` ; le focus reste en négatif plein.
- Transition 200 ms `ease-out-expo` sur couleur et transformation.

### Navigation
Barre d'onglets en pilules : les quatre onglets de navigation sont groupés dans une pilule `surface-raised` (`p-1.5`), les onglets d'outils sont libres à droite. Onglet au repos : texte `content-muted` ; sélectionné : voile `content/25`, texte `content` ; focalisé : fond `content`, texte `surface`. Un onglet est sélectionné quand il prend le focus ; Bas entre dans l'écran, Haut depuis la première rangée revient à l'onglet.

### Cards
Une œuvre est un seul bouton dont le nom accessible est le texte visible (titre, sous-titre, badge).
- Image dans un cadre `rounded-card` sur `surface-raised` ; sans image, l'initiale du titre (article ignoré) en Display extra-gras à 25 % de `content`.
- Légende sous l'image : titre en Label `content-muted`, qui passe en `content` au focus ; sous-titre en Label muet.
- **Focus** : l'image monte de 0.75rem, anneau `focus` 4px décalé de 4px, ombre portée ; 300 ms `ease-out-expo`. **Survol** : montée de 0.25rem seulement.
- **Progression** : barre pilule de 0.75rem en bas de l'image, rail `surface/70`, remplissage `accent`.
- **Badge** (« À vérifier ») : pilule `content` sur texte `surface`, coin haut gauche de l'image, suit la montée.

### Shelf (signature)
Étagère titrée : titre en Title et détail muet, rangée de cartes posées sur un rebord `surface-raised` de 1.125rem calé exactement sous les images (`ART_HEIGHT_REM`). Flèches de défilement pour la souris seulement (`pointer-fine`), rondes, `surface/85`, visibles au survol de la rangée, hors focus et hors lecteur d'écran. Une étagère vide n'est pas rendue.

### Billboard (signature)
L'œuvre tirée de l'étagère et tournée vers la pièce : panneau `rounded-panel` `surface-raised` de 23rem, image de fond sur les trois quarts droits sous un voile, affiche 2:3 posée en avant avec ombre, titre Display, méta en Body semi-gras muet, synopsis deux lignes, puis pilule primaire (« Reprendre » ou « Lecture ») et pilule ghost (« Tous les films »). Au démarrage, la pilule primaire prend le focus.

### List rows
Épisodes, pistes : ligne `rounded-card` `surface-raised`, `p-5` ; survol `content/15` ; focus en négatif avec l'anneau papier ; les parties internes suivent par `group-focus:`.

### Dialogs
Plein écran sur `surface`, contenu dans une colonne `max-w-5xl`, titre en Title ; le focus entre à l'ouverture, revient à l'ouvreur à la fermeture.

## Do's and Don'ts

### Do:
- **Do** utiliser les rôles (`bg-surface-raised`, `text-content-muted`, `bg-accent`…) et leurs opacités, jamais une valeur brute.
- **Do** dessiner le focus avec `focus:` (pas `focus-visible:`) : anneau `focus` 4px décalé de 4px, et fond `content` / texte `surface` sur les contrôles.
- **Do** poser les rangées d'œuvres sur un rebord `surface-raised` de 1.125rem qui court sur toute la largeur.
- **Do** réserver la sauge (`accent`) à l'action principale et à la progression de reprise.
- **Do** écrire toutes les dimensions en `rem` sur l'unité 0.375rem, et les textes sur l'échelle `text-tv-*`.
- **Do** prévoir l'absence d'image (initiale sur `surface-raised`) : une bibliothèque sans métadonnées reste utilisable.
- **Do** utiliser les icônes SVG de `components/icons.tsx` (trait 2.5, `currentColor`), décoratives.

### Don't:
- **Don't** reproduire Netflix : pas de dégradé sombre flottant en fond de page, pas de rouge de marque, pas de rangée sans rebord.
- **Don't** utiliser la sauge pour le focus, la sélection ou un ornement.
- **Don't** descendre sous `text-tv-sm` ni réintroduire l'échelle `text-xs`…`text-9xl`.
- **Don't** donner une ombre à un élément au repos : l'ombre appartient à l'œuvre soulevée et à l'affiche posée en avant.
- **Don't** utiliser `disabled` natif sur un contrôle : `aria-disabled` le garde focalisable.
- **Don't** poser la taille de texte sur `<html>` : elle deviendrait la taille racine et ferait varier tous les `rem`.
- **Don't** charger une police ou une image par le réseau depuis l'interface.
