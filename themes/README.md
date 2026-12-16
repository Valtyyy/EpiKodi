# Thèmes

Un thème décrit les couleurs de l'interface (télé et télécommande) dans un fichier JSON, sans toucher
au code. Le thème par défaut est `default/theme.json`.

## Format

Le format est défini par le JSON Schema [`theme.schema.json`](theme.schema.json). La clé `$schema`
active la complétion et la validation dans les éditeurs.

```json
{
  "$schema": "../theme.schema.json",
  "name": "Par défaut",
  "colors": {
    "surface": "#1a1714",
    "surface-raised": "#2b2520",
    "content": "#f0ebe3",
    "content-muted": "#b3aa9e",
    "accent": "#8cc7b1",
    "accent-content": "#0f241d",
    "focus": "#f0ebe3",
    "danger": "#ff9a8a"
  }
}
```

| Rôle | Usage |
|---|---|
| `surface` | Fond de l'écran |
| `surface-raised` | Fond des champs, touches et panneaux |
| `content` | Texte principal ; fond de l'élément focalisé (dessiné en négatif) et des badges |
| `content-muted` | Texte secondaire, légendes, bordures |
| `accent` | Action principale (« Reprendre », « Lire ») et barres de progression |
| `accent-content` | Texte posé sur `accent` |
| `focus` | Contour de l'élément focalisé |
| `danger` | Erreurs |

Règles :

- les huit rôles sont obligatoires, aucune autre clé n'est acceptée ;
- une couleur s'écrit `#rrggbb` : pas de transparence, pas de nom (`red`), pas de forme courte
  (`#fff`), sinon le contraste ne peut pas être calculé.

## Contraste

Au chargement, chaque paire texte / fond utilisée par l'interface doit atteindre **4,5:1**
(WCAG 2.2, critère 1.4.3). Un thème qui échoue sur une seule paire est refusé en entier, avec un
message par paire, par exemple :

```text
Contraste insuffisant entre « content-muted » et « surface-raised » : 2.62:1, minimum 4.5:1.
```

Paires vérifiées (texte, fond) :

| Texte | Fond |
|---|---|
| `content` | `surface`, `surface-raised` |
| `content-muted` | `surface`, `surface-raised` |
| `accent` | `surface` |
| `accent-content` | `accent` |
| `surface` | `content` (ligne ou touche focalisée, dessinée en négatif) |
| `focus` | `surface`, `surface-raised` |
| `danger` | `surface`, `surface-raised` |

La liste fait foi dans `ui/shared/src/theme/theme.ts` (`CONTRAST_PAIRS`). Une nouvelle combinaison
de couleurs dans l'interface doit y être ajoutée.

## Application

`parseTheme()` valide le fichier, `applyTheme()` écrit les couleurs dans les variables CSS `--om-*`
de la page. Tailwind les lit par `@theme inline` (`ui/shared/src/theme.css`) : `bg-surface` vaut
`var(--om-surface)`. Changer de thème revient à réécrire ces variables, sans recompiler.
