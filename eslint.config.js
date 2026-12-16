import js from "@eslint/js";
import globals from "globals";
import reactHooks from "eslint-plugin-react-hooks";
import reactRefresh from "eslint-plugin-react-refresh";
import tseslint from "typescript-eslint";
import betterTailwind from "eslint-plugin-better-tailwindcss";

export default tseslint.config(
  {
    ignores: [
      "**/dist/**",
      "**/node_modules/**",
      "**/generated/**",
      "src-tauri/**",
      "crates/**",
      "spikes/**",
      "target/**",
      // Third-party agent skill (skills-lock.json): vendored as published.
      ".agents/skills/impeccable/**",
    ],
  },
  js.configs.recommended,
  tseslint.configs.recommended,
  {
    files: ["**/*.{ts,tsx}"],
    languageOptions: { globals: { ...globals.browser } },
    plugins: { "react-hooks": reactHooks, "react-refresh": reactRefresh },
    rules: {
      ...reactHooks.configs.recommended.rules,
      "react-refresh/only-export-components": ["warn", { allowConstantExport: true }],
      // C1: playback only through libmpv. Covers every way to get a media element in
      // the webview, not only JSX; tested in eslint.config.test.js.
      "no-restricted-syntax": [
        "error",
        {
          selector: "JSXOpeningElement[name.name=/^(video|audio)$/]",
          message: "C1: <video>/<audio> are forbidden, playback goes through libmpv.",
        },
        {
          // `new Audio()` and `new window.Audio()`.
          selector:
            "NewExpression[callee.name='Audio'], NewExpression[callee.property.name='Audio']",
          message: "C1: new Audio() is forbidden, playback goes through libmpv.",
        },
        {
          // document.createElement, React.createElement and an imported createElement.
          // Case-insensitive: the DOM creates a <video> from "VIDEO" too.
          selector: [
            "CallExpression[callee.name='createElement'][arguments.0.value=/^(video|audio)$/i]",
            "CallExpression[callee.property.name='createElement'][arguments.0.value=/^(video|audio)$/i]",
            "CallExpression[callee.property.name='createElementNS'][arguments.1.value=/^(video|audio)$/i]",
            // Same calls with a template literal: `video` has no `.value`, only quasis.
            "CallExpression[callee.name='createElement'][arguments.0.quasis.0.value.raw=/^(video|audio)$/i]",
            "CallExpression[callee.property.name='createElement'][arguments.0.quasis.0.value.raw=/^(video|audio)$/i]",
            "CallExpression[callee.property.name='createElementNS'][arguments.1.quasis.0.value.raw=/^(video|audio)$/i]",
          ].join(", "),
          message: "C1: <video>/<audio> are forbidden, playback goes through libmpv.",
        },
      ],
    },
  },
  {
    // Components reach the backend through useApi/useTvApi only, so each one also runs
    // on the fake client and on the phone (ARCHITECTURE.md section 6).
    files: ["ui/**/*.{ts,tsx}"],
    ignores: ["ui/tv/src/api/tauri.ts"],
    rules: {
      "no-restricted-imports": [
        "error",
        {
          patterns: [
            {
              group: ["@tauri-apps/*"],
              message: "Only ui/tv/src/api/tauri.ts may import Tauri; use useApi()/useTvApi().",
            },
          ],
        },
      ],
    },
  },
  {
    // Only correctness rules: class order is owned by prettier-plugin-tailwindcss.
    // no-unknown-classes is what rejects default palette classes (bg-blue-500),
    // since theme.css removes them with `--color-*: initial`. entryPoint is resolved
    // from cwd: a path from the repo root silently falls back to the default theme.
    files: ["ui/tv/**/*.tsx", "ui/shared/**/*.tsx"],
    ...betterTailwind.configs["correctness-error"],
    rules: {
      ...betterTailwind.configs["correctness-error"].rules,
      // Focus moved by script (spatial navigation, phone remote) may not match
      // :focus-visible, and the TV focus must always show (ARCHITECTURE.md section 6).
      "better-tailwindcss/no-restricted-classes": [
        "error",
        {
          restrict: [
            {
              pattern: "^(.*:)?focus-visible:(.*)$",
              fix: "$1focus:$2",
              message: "Use focus: on the TV, focus-visible: misses script-moved focus.",
            },
          ],
        },
      ],
    },
    settings: {
      "better-tailwindcss": { entryPoint: "src/index.css", cwd: "ui/tv" },
    },
  },
  {
    files: ["*.js", "**/*.config.{js,ts}", "**/vite.config.ts"],
    languageOptions: { globals: { ...globals.node } },
  },
);
