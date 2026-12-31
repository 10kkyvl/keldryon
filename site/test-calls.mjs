// Evaluate each published fragment with a recorder, never against a server.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, writeFileSync, copyFileSync, mkdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { methods } from './src/lib/server/content.js';
import { calls } from './src/lib/server/calls.js';

const dir = mkdtempSync(join(tmpdir(), 'keldryon-calls-'));
const vars = ['proof', 'secret', 'request_id', 'period', 'token', 'admin_token', 'server_token'];
const bind = (prefix, end = '') => vars.map((v) => prefix + v + '="' + v + '"' + end).join('\n');
const batch = (index, start, end) => methods.map((m) => start + calls(m).code[index] + end).join('\n');
function checkShape(value, shape) {
  if (Array.isArray(shape)) {
    assert(Array.isArray(value));
    for (const item of value) checkShape(item, shape[0]);
  } else if (typeof shape === 'object') {
    for (const [key, field] of Object.entries(shape)) {
      if (!key.endsWith('?')) checkShape(value[key], field);
    }
    for (const key in value) assert(key in shape || key + '?' in shape);
  } else if (shape !== 'json') assert.equal(typeof value, shape.replace('?', ''));
}
function run(file, source, command, ...args) {
  writeFileSync(join(dir, file), source);
  const output = execFileSync(command, args, { cwd: dir, encoding: 'utf8', timeout: 150000 });
  const records = output
    .trim()
    .split('\n')
    .map((line) => JSON.parse(line));
  assert.equal(records.length, methods.length);
  records.forEach(([name, input, token], i) => {
    assert.equal(name, methods[i].name);
    assert.equal(token, calls(methods[i]).auth);
    checkShape(input, methods[i].schema.input);
  });
  return records;
}
try {
  const ts = run(
    'calls.mts',
    `
    function rpc(op:string, input:object, token=''){console.log(JSON.stringify([op,input,token]))}
    ${bind('const ', ';')}
    ${batch(1, '{', '}')}
 `,
    process.execPath,
    'calls.mts'
  );
  const lua = run(
    'calls.lua',
    `
    local json=require('dkjson')
    local function rpc(op,input,token)
      if not next(input) then setmetatable(input,{__jsontype="object"}) end
      print(json.encode({op,input,token or ""}))
    end
    ${bind('local ')}
    ${batch(0, 'do ', ' end')}
 `,
    'lua',
    'calls.lua'
  );
  assert.deepEqual(lua, ts);
  const go = run(
    'calls.go',
    `package main
 import ("encoding/json";"os")
 type Object=map[string]any
 func rpc(op string,body Object,token string)Object{if err:=json.NewEncoder(os.Stdout).Encode([]any{op,body,token});err!=nil{panic(err)};return Object{}}
 func main(){
 ${bind('var ')}
 ${batch(2, '{', '}')}
 }
 `,
    'go',
    'run',
    'calls.go'
  );
  assert.deepEqual(go, ts);
  mkdirSync(join(dir, 'src'));
  for (const name of ['Cargo.toml', 'Cargo.lock'])
    copyFileSync('../examples/http/rust/' + name, join(dir, name));
  const rust = run(
    'src/main.rs',
    `use serde_json::{json,Value};
 fn rpc(op:&str,input:Value,token:&str)->Result<(),()>{
   println!("{}",json!([op,input,token]));Ok(())
 }
 fn main()->Result<(),()>{
 ${bind('let ', ';')}
 ${batch(3, '{', ' let _ = result; }')}
 Ok(())
 }
 `,
    'cargo',
    'run',
    '--quiet',
    '--locked'
  );
  assert.deepEqual(rust, ts);
  console.log(
    'Four language samples agree for ' +
      ts.length +
      ' RPCs. Payloads recorded locally, no network calls.'
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
