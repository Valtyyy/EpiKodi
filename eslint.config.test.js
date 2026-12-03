// Tests the C1 guard of eslint.config.js (no media element in the webview) against the
// real config, so a later config change that drops or shadows the rule fails here.
import assert from "node:assert/strict";
import { dirname } from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { ESLint } from "eslint";

const eslint = new ESLint({ cwd: dirname(fileURLToPath(import.meta.url)) });

// The rule must hold in every UI package.
const FILES = ["ui/tv/src/Probe.tsx", "ui/remote/src/Probe.tsx", "ui/shared/src/Probe.tsx"];

async function c1Errors(code, filePath) {
  const [result] = await eslint.lintText(code, { filePath });
  return result.messages.filter((m) => m.severity === 2 && m.message.startsWith("C1:"));
}

const FORBIDDEN = {
  "<video>": "export const x = <video />;",
  "<audio>": "export const x = <audio src='a.mp3' />;",
  "new Audio()": "export const x = new Audio('a.mp3');",
  "new window.Audio()": "export const x = new window.Audio();",
  "document.createElement": "export const x = document.createElement('video');",
  "createElement in capitals": "export const x = document.createElement('AUDIO');",
  "createElement with a template literal": "export const x = document.createElement(`video`);",
  "document.createElementNS":
    "export const x = document.createElementNS('http://www.w3.org/1999/xhtml', 'video');",
  "React.createElement":
    "import React from 'react';\nexport const x = React.createElement('audio');",
  "imported createElement":
    "import { createElement } from 'react';\nexport const x = createElement('video');",
};

const ALLOWED = {
  "other elements": "export const x = <div><img alt='' src='a.png' /></div>;",
  "a component named like a media element":
    "const Video = () => null;\nexport const x = <Video />;",
  "createElement of another tag": "export const x = document.createElement('div');",
  "the word as data": "export const kind = 'video';",
};

describe("C1 lint rule", () => {
  for (const filePath of FILES) {
    describe(filePath, () => {
      for (const [name, code] of Object.entries(FORBIDDEN)) {
        it(`rejects ${name}`, async () => {
          assert.equal((await c1Errors(code, filePath)).length, 1);
        });
      }
      for (const [name, code] of Object.entries(ALLOWED)) {
        it(`accepts ${name}`, async () => {
          assert.deepEqual(await c1Errors(code, filePath), []);
        });
      }
    });
  }
});
