import { highlight } from '../../lib/server/highlight.js';
import { repo } from '../../lib/paths.js';
import { room } from '../../lib/server/content.js';

export function load() {
  // A short path through the same conversation exercised by the Rust client.
  const frames = [
    [1, 'create', 'joined'],
    [2, 'join', 'joined'],
    [1, 'say', 'message'],
    [3, 'say', 'error'],
    [2, 'leave', 'left']
  ].map(([client, op, event]) => {
    const frame = room.find(
      (r) => r.client === client && r.send?.op === op && r.expect.event === event
    );
    if (!frame) throw Error(`Missing room example: ${client} ${op} ${event}`);
    return {
      ...frame,
      sendHtml: highlight(JSON.stringify(frame.send), 'json'),
      expectHtml: highlight(JSON.stringify(frame.expect), 'json')
    };
  });
  const commands = [
    'git clone ' + repo + '.git\ncd keldryon\ncargo run --locked -- demo',
    'cargo build --locked\npython3 -B tools/guest.py',
    'cargo build --locked\npython3 -B tools/arena.py',
    'cargo build --locked\npython3 -B tools/godot.py --require-engine'
  ].map((text) => ({ text, html: text.split('\n').map((line) => highlight(line, 'sh')) }));
  return { frames, commands };
}
