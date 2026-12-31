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
    return frame;
  });
  return { frames };
}
