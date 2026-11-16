// Renders every docs/diagrams/src/*.d2 to a light and a dark SVG in docs/diagrams/.
// Usage: node docs/diagrams/build.js   (needs the D2 CLI on PATH: https://d2lang.com)
//
// Each source holds only the diagram. This script prepends the palette (as D2 vars),
// the theme overrides and the shared classes, once per colour mode, so both modes
// stay in step with the page's own colour tokens in docs/architecture.html.
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

const palettes = {
  light: {
    fg: '#141a22', muted: '#586273', line: '#c9d0da',
    surface: '#ffffff', surface2: '#f2f4f7',
    accent: '#1f5fbf', accentSoft: '#e6eefa',
    extFill: '#f7f8fa', extStroke: '#8a95a6',
    warn: '#9a5b00', warnSoft: '#fdf1df',
    ok: '#1d7a4c', okSoft: '#e3f4ea',
  },
  dark: {
    fg: '#e5e9f0', muted: '#9aa4b4', line: '#3a4350',
    surface: '#151a22', surface2: '#1b212b',
    accent: '#7fa8ff', accentSoft: '#1d2a45',
    extFill: '#1f2530', extStroke: '#6b7686',
    warn: '#f0b45c', warnSoft: '#33270f',
    ok: '#62c994', okSoft: '#15301f',
  },
};

function header(p) {
  const v = Object.entries(p).map(([k, c]) => `  ${k}: "${c}"`).join('\n');
  return `vars: {
${v}
  d2-config: {
    theme-overrides: {
      N1: "${p.fg}"
      N2: "${p.muted}"
      N3: "${p.muted}"
      N4: "${p.line}"
      N5: "${p.line}"
      N6: "${p.surface2}"
      N7: "${p.surface}"
      B1: "${p.accent}"
      B2: "${p.accent}"
      B3: "${p.line}"
      B4: "${p.surface2}"
      B5: "${p.surface2}"
      B6: "${p.surface}"
      AA2: "${p.accent}"
      AA4: "${p.accentSoft}"
      AA5: "${p.surface2}"
      AB4: "${p.accentSoft}"
      AB5: "${p.surface2}"
    }
  }
}

classes: {
  person: {
    shape: person
    style: { fill: \${accentSoft}; stroke: \${accent}; font-color: \${fg}; stroke-width: 2 }
  }
  core: {
    style: { fill: \${accentSoft}; stroke: \${accent}; font-color: \${fg}; stroke-width: 2; border-radius: 8; font-size: 15 }
  }
  store: {
    shape: cylinder
    style: { fill: \${accentSoft}; stroke: \${accent}; font-color: \${fg}; stroke-width: 2; font-size: 15 }
  }
  queue: {
    shape: queue
    style: { fill: \${accentSoft}; stroke: \${accent}; font-color: \${fg}; stroke-width: 2; font-size: 15 }
  }
  ext: {
    style: { fill: \${extFill}; stroke: \${extStroke}; font-color: \${fg}; stroke-width: 2; border-radius: 8; font-size: 15 }
  }
  later: {
    style: { fill: \${surface}; stroke: \${extStroke}; font-color: \${muted}; stroke-dash: 4; border-radius: 8; font-size: 15 }
  }
  group: {
    style: { fill: \${surface2}; stroke: \${line}; font-color: \${muted}; border-radius: 12; stroke-width: 1; font-size: 14; bold: true }
  }
  inner: {
    style: { fill: \${surface}; stroke: \${line}; font-color: \${muted}; border-radius: 10; stroke-width: 1; font-size: 13; bold: true }
  }
  decision: {
    shape: diamond
    style: { fill: \${surface}; stroke: \${extStroke}; font-color: \${fg}; stroke-width: 2; font-size: 14 }
  }
  refuse: {
    style: { fill: \${warnSoft}; stroke: \${warn}; font-color: \${fg}; stroke-width: 2; border-radius: 8; font-size: 15 }
  }
  allow: {
    style: { fill: \${okSoft}; stroke: \${ok}; font-color: \${fg}; stroke-width: 2; border-radius: 8; font-size: 15 }
  }
  reply: {
    style: { stroke-dash: 4 }
  }
  soon: {
    style: { stroke-dash: 4 }
  }
  # An invisible grid cell around a box, so a stretched row doesn't stretch the box.
  cell: {
    style: { fill: transparent; stroke: transparent }
  }
  # Swimlane lines, one colour per lane (docs/diagrams/src/nats-lanes.d2).
  lq: {
    style: { stroke: \${accent}; stroke-width: 3; font-color: \${fg}; font-size: 15 }
  }
  lc: {
    style: { stroke: \${ok}; stroke-width: 3; font-color: \${fg}; font-size: 15 }
  }
  la: {
    style: { stroke: \${warn}; stroke-width: 3; font-color: \${fg}; font-size: 15 }
  }
  lp: {
    style: { stroke: \${extStroke}; stroke-width: 3; stroke-dash: 5; font-color: \${fg}; font-size: 15 }
  }
}

(** -> **)[*].style.stroke: \${muted}
(** -> **)[*].style.font-color: \${fg}
(** -> **)[*].style.font-size: 14
(** -> **)[*].style.italic: false
(** -> **)[*].style.stroke-width: 2

`;
}

const here = __dirname;
const srcDir = path.join(here, 'src');
const buildDir = path.join(here, '.build');
fs.mkdirSync(buildDir, { recursive: true });

const only = process.argv.slice(2);
for (const file of fs.readdirSync(srcDir).filter((f) => f.endsWith('.d2'))) {
  const name = path.basename(file, '.d2');
  if (only.length && !only.includes(name)) continue;
  // Strip a UTF-8 byte-order mark: D2 would read it as part of the first key.
  const body = fs.readFileSync(path.join(srcDir, file), 'utf8').replace(/^﻿/, '');
  for (const [mode, p] of Object.entries(palettes)) {
    const tmp = path.join(buildDir, `${name}.${mode}.d2`);
    const out = path.join(here, `${name}-${mode}.svg`);
    fs.writeFileSync(tmp, header(p) + body);
    execFileSync('d2', [
      '--layout', 'elk', '--theme', '0', '--pad', '16',
      // Tighter than ELK's defaults, so diagrams fit the page's content width at close to 1:1.
      '--elk-nodeNodeBetweenLayers', '48',
      '--elk-edgeNodeBetweenLayers', '24',
      '--elk-padding', '[top=44,left=24,bottom=24,right=24]',
      tmp, out,
    ], { stdio: 'inherit' });
  }
}
