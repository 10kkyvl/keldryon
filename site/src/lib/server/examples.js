import { readFileSync } from 'node:fs';
import { highlight } from './highlight.js';
import { calls } from './calls.js';

const syntax = ['lua', 'ts', 'go', 'rust', 'gdscript'];
const languages = ['lua', 'ts', 'go', 'rust', 'godot'];

function snippet(text, lang) {
  return { text, html: highlight(text, lang) };
}

function setup(role, auth) {
  const name = role === 'public' ? 'access' : role;
  const cred = auth ? ', ' + auth : '';
  const type = role[0].toUpperCase() + role.slice(1);
  return [
    'local k = require("keldryon")\nlocal ' + name + ' = assert(k.' + role + '(port' + cred + '))',
    'import { ' +
      role +
      'Client } from "./sdk/index.ts";\nconst ' +
      name +
      ' = ' +
      role +
      'Client(port' +
      cred +
      ');',
    'ctx := context.Background()\n' +
      name +
      ', err := keldryon.New' +
      type +
      '(port' +
      cred +
      ')\nif err != nil { return err }',
    'use keldryon_sdk::*;\nlet ' +
      name +
      ' = ' +
      type +
      'Client::new(port' +
      (auth ? ', &' + auth : '') +
      ')?;',
    'const Client = preload("res://addons/keldryon/operations.gd")\nvar ' +
      name +
      ' := Client.new(port, "' +
      role +
      '"' +
      cred +
      ')\nadd_child(' +
      name +
      ')'
  ];
}

export function operationExamples(method) {
  const { auth, role, variables, code, sdk } = calls(method);
  const start = setup(role, auth);
  return {
    auth,
    variables,
    code: {
      sdk: sdk.map((text, i) => ({ ...snippet(text, syntax[i]), setup: snippet(start[i], syntax[i]) })),
      http: code.map((text, i) => snippet(text, syntax[i]))
    }
  };
}

function program(file, i, mode) {
  const id = languages[i];
  const script = {
    arena: 'cargo xtask arena-clients',
    edge: 'cargo xtask edge --engine godot --only',
    session: 'cargo xtask player-session',
    http: 'cargo xtask examples'
  }[mode] ?? ('cargo xtask examples --' + mode);
  const command = 'cargo build --locked\n' + script + ' ' + id;
  const text = readFileSync('../' + file, 'utf8').trimEnd();
  const room = mode === 'guest' || mode === 'resume';
  return { ...snippet(text, syntax[i]), file, room, websocket: room || mode === 'arena' || mode === 'edge', command: snippet(command, 'sh') };
}

export function programs(scenario) {
  const examples = {};
  for (const mode of scenario ? [scenario] : ['sdk', 'guest']) {
    const name = mode === 'sdk' ? 'profile' : mode;
    examples[scenario ? 'sdk' : mode] = [
      'lua/examples/' + name + '.lua',
      'examples/' + name + '.mts',
      'go/examples/' + name + '/main.go',
      'rust/examples/' + name + '.rs',
      'examples/' + name + '.gd'
    ].map((file, i) => program('sdk/' + file, i, mode));
  }
  if (scenario) return examples;
  examples.http = ['profile.lua', 'profile.mts', 'profile.go', 'rust/src/main.rs'].map((file, i) =>
    program('examples/http/' + file, i, 'http')
  );
  return examples;
}
