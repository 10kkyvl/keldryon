// Original pixel landscape for the room relay. Render once at build time.
import { deflateSync, crc32 } from 'node:zlib';

// Night shifts the ridges into blue shadow but keeps both players and lamps warm.
const moonlight = {
  '8bd7d4': '101e3b',
  ffedbc: '6978aa',
  fffdd2: 'fffbdd',
  ffb266: 'a3dfef',
  fff5d2: '394979',
  ffe4b2: '576695',
  fff3d2: '6478a1',
  367271: '192b4c',
  accec1: '444e80',
  '85bab2': '283d66',
  aed1bd: '5e659e',
  '86c1b4': '384f7c',
  '9cc8be': '525785',
  '72aca9': '303f6e',
  a4ccbb: '505d89',
  '72b5ac': '354773',
  fff0cb: '99b8d3',
  '62a9a0': '264667',
  '438f85': '193454',
  327975: '102b47',
  b6e0c5: '33738a',
  '398e8c': '112d4f',
  daecbe: '5fa7b2',
  '8acdb2': '256480',
  ffdf9c: '9cdce0',
  ffcb86: '74b9cd',
  '143f45': '081a2f',
  '25605c': '112c47',
  '35736a': '214459',
  498960: '1c5754',
  a8c965: '52ad8b',
  cbd46f: '9cdfac',
  '679e54': '279782',
  589854: '337869',
  175755: '0b2b3b',
  '34766a': '16615d',
  '173f43': '142235',
  '153f45': '091427',
  '34706a': '26415a',
  215359: '172b49',
  '204b4b': '132944',
  '88afa0': '71aabd',
  '102f39': '071324',
  123841: '301f36',
  679689: '49758c',
  '51877a': '376384',
  '225b59': '0b2b3a',
  398173: '14465a',
  205452: '0b2138',
  337461: '214859',
  '123f43': '08182b',
  246354: '103348',
  '0e383d': '071422',
  '1b544c': '113044',
  '0e353b': '071422',
  '1b534c': '133441',
  '1a5350': '0b2437',
  '0c383c': '081620'
};

export function landscape(night = false) {
  const width = 640,
    height = 264;
  const data = Buffer.alloc((width * 3 + 1) * height);
  let seed = 7350;
  function rnd(n) {
    seed = (Math.imul(1664525, seed) + 1013904223) >>> 0;
    return Math.floor((seed / 4294967296) * n);
  }
  const colors = new Map();
  function rgb(color) {
    if (night) color = moonlight[color] || color;
    if (!colors.has(color))
      colors.set(
        color,
        color.match(/../g).map((c) => parseInt(c, 16))
      );
    return colors.get(color);
  }
  function rect(x, y, w, h, color) {
    const [r, g, b] = Array.isArray(color) ? color : rgb(color);
    x = Math.round(x);
    y = Math.round(y);
    for (let j = Math.max(0, y); j < Math.min(height, y + h); j++) {
      for (let i = Math.max(0, x); i < Math.min(width, x + w); i++) {
        const p = j * (width * 3 + 1) + 1 + i * 3;
        data[p] = r;
        data[p + 1] = g;
        data[p + 2] = b;
      }
    }
  }
  function mix(a, b, t) {
    return rgb(a).map((c, i) => Math.round(c + (rgb(b)[i] - c) * t));
  }
  function line(x, y, X, Y, c) {
    const steps = Math.max(Math.abs(X - x), Math.abs(Y - y), 1);
    for (let i = 0; i <= steps; i++)
      rect(x + ((X - x) * i) / steps, y + ((Y - y) * i) / steps, 1, 1, c);
  }
  function poly(points, c) {
    const ys = points.map((p) => p[1]);
    for (let y = Math.min(...ys); y < Math.max(...ys); y++) {
      const cuts = [];
      points.forEach(([x1, y1], i) => {
        const [x2, y2] = points[(i + 1) % points.length];
        if ((y1 <= y && y2 > y) || (y1 > y && y2 <= y))
          cuts.push(Math.round(x1 + ((y - y1) * (x2 - x1)) / (y2 - y1)));
      });
      cuts.sort((a, b) => a - b);
      for (let i = 0; i < cuts.length; i += 2) rect(cuts[i], y, cuts[i + 1] - cuts[i], 1, c);
    }
  }
  for (let y = 0; y < height; y++) rect(0, y, width, 1, mix('8bd7d4', 'ffedbc', Math.min(1, y / 152)));
  if (night) {
    const saved = seed;
    for (let i = 0; i < 195; i++) {
      const x = 228 + rnd(412),
        y = rnd(102);
      rect(x, y, 1, 1, ['c0dfdc', '7595bd', '667bb1'][rnd(3)]);
      if (i % 17 === 0) {
        rect(x - 1, y, 3, 1, '9baede');
        rect(x, y - 1, 1, 3, '9baede');
        rect(x, y, 1, 1, 'ffffdf');
      }
    }
    seed = saved;
  }
  // Sun or moon above the far ridge.
  for (let y = -35; y <= 35; y++) {
    const d = Math.round(Math.sqrt(35 ** 2 - y * y));
    rect(519 - d, 78 + y, d * 2, 1, mix('fffdd2', 'ffb266', (y + 35) / 70));
  }
  if (night) {
    for (const [x, y, w] of [
      [507, 58, 7],
      [513, 63, 10],
      [498, 69, 4],
      [535, 64, 6],
      [530, 91, 5]
    ]) {
      rect(x, y, w, 3, 'c7e7e6');
      rect(x + 2, y - 1, w - 3, 5, 'c7e7e6');
    }
  }
  function cloud(x, y, w) {
    for (let i = 0; i < w; i++) {
      const t = i / w;
      const h = Math.round(
        Math.max(0, Math.sin(t * 3.14) * 0.09 + Math.sin(t * 19) * 0.026 + Math.cos(t * 33) * 0.012) * w
      );
      rect(x + i, y - h, 1, h, 'fff5d2');
      if (h > 3) rect(x + i, y - 2, 1, 2, 'ffe4b2');
    }
    rect(x - 10, y + 2, w * 0.65, 1, 'fff3d2');
    rect(x + w * 0.7, y + 3, w * 0.4, 1, 'fff3d2');
  }
  for (const cloudInfo of [
    [264, 60, 100],
    [369, 43, 51],
    [557, 36, 95],
    [490, 89, 88],
    [286, 111, 89],
    [546, 67, 96],
    [237, 85, 58]
  ])
    cloud(...cloudInfo);
  for (const [x, y] of [
    [365, 70],
    [376, 64],
    [387, 73],
    [552, 47],
    [564, 43]
  ]) {
    line(x - 3, y - 1, x, y + 1, '367271');
    line(x, y + 1, x + 3, y - 2, '367271');
  }
  function peak(x, y, w, light, shade) {
    const foot = 182;
    const p = [
      [x - w, foot],
      [(x - w * 0.6) | 0, y + 48],
      [(x - w * 0.49) | 0, y + 45],
      [x - 12, y + 12],
      [x - 7, y + 12],
      [x, y],
      [x + 7, y + 8],
      [x + 11, y + 6],
      [(x + w * 0.55) | 0, y + 46],
      [x + w, foot]
    ];
    poly(p, light);
    poly(
      [
        [x, y],
        [x + 7, y + 8],
        [x + 11, y + 6],
        [(x + w * 0.55) | 0, y + 46],
        [x + w, foot],
        [x - 22, foot],
        [x + 6, y + 43],
        [x - 5, y + 37],
        [x + 5, y + 17]
      ],
      shade
    );
    poly(
      [
        [x - 32, y + 27],
        [x - 12, y + 12],
        [x - 7, y + 12],
        [x, y],
        [x + 7, y + 8],
        [x + 11, y + 6],
        [x + 27, y + 24],
        [x + 12, y + 15],
        [x + 9, y + 20],
        [x + 3, y + 12],
        [x - 6, y + 24],
        [x - 7, y + 17]
      ],
      'fff0cb'
    );
    for (let j = 0; j < 24; j++) {
      const u = rnd(24),
        v = y + 25 + rnd(42);
      line(x - u, v, x - u - 8, v + 10, light);
    }
  }
  peak(332, 82, 95, 'accec1', '85bab2');
  peak(401, 103, 87, 'aed1bd', '86c1b4');
  peak(601, 60, 99, '9cc8be', '72aca9');
  peak(540, 109, 98, 'a4ccbb', '72b5ac');
  function pine(x, y, h, c, light) {
    rect(x - 1, y - h, 2, h, c);
    for (let i = 0; i < h * 0.93; i++) {
      const w = Math.floor(
        ((i / h) * 0.1 + 0.075) * h * (0.47 + (0.47 * (i % Math.ceil(h / 5))) / Math.ceil(h / 5)) +
          rnd(2) -
          1
      );
      if (i > h * 0.85 && rnd(3) === 0) continue;
      rect(x - w, y - h + i, w * 2 + 1, 1, c);
      if (light && rnd(3) !== 0) rect(x - w, y - h + i, 1 + rnd(Math.max(1, w)), 1, light);
    }
  }
  function ridge(y, amp, color, tree) {
    for (let x = 0; x < width; x++) {
      const top = Math.round(
        y + Math.sin(x * 0.037 + amp) * amp + Math.cos(x * 0.081) * amp * 0.35 + rnd(3)
      );
      rect(x, top, 1, 200 - top, color);
      if (x % 3 === 0) pine(x, top + 3, tree + rnd(tree), color);
    }
  }
  ridge(151, 14, '62a9a0', 5);
  ridge(171, 11, '438f85', 8);
  ridge(185, 6, '327975', 7);
  for (let y = 192; y < height; y++) {
    rect(0, y, width, 1, mix('b6e0c5', '398e8c', (y - 192) / 72));
    for (let i = 0; i < 54; i++) rect(rnd(width), y, 1 + rnd(10), 1, y < 216 ? 'daecbe' : '8acdb2');
    for (let i = 0; i < 7; i++) rect(485 + rnd(60), y, 1 + rnd(15), 1, y < 220 ? 'ffdf9c' : 'ffcb86');
  }
  function rock(x, y, w, floor) {
    poly(
      [
        [x, y],
        [x + w, y],
        [x + w + 6, y + 18],
        [x + w - 3, y + 27],
        [x + w + 9, floor],
        [x - 12, floor],
        [x + 3, y + 13]
      ],
      '143f45'
    );
    for (let i = 0; i < w; i += 3 + rnd(7)) {
      const h = rnd(12) + 4;
      rect(x + i, y + 2, 5, h, '25605c');
      rect(x + i, y + 5, 2, h + 4, '35736a');
    }
    rect(x - 3, y - 1, w + 6, 5, '498960');
    rect(x - 2, y - 2, w + 4, 3, 'a8c965');
    for (let i = 0; i < w; i++) {
      const xx = x + rnd(w);
      rect(xx, y - 2 - rnd(3), 2, 1 + rnd(3), ['cbd46f', '679e54', 'fba45f'][rnd(3)]);
      if (i % 4 === 0) rect(xx, y + 2, 1, rnd(6), '589854');
    }
  }
  rock(406, 176, 81, 210);
  for (const x of [411, 421, 434, 473, 481]) pine(x, 173, 24 + rnd(18), '175755', '34766a');
  // A relay tower built from stacked, shaded server units.
  const x = 450;
  rect(x - 7, 72, 14, 99, '173f43');
  rect(x - 1, 44, 2, 43, '284c49');
  for (let i = 0; i < 25; i++) {
    const top = 45 + Math.round(Math.sin(i * 0.23) * 2);
    rect(x + 1 + i, top, 1, 12 - Math.max(0, i - 18), 'e76435');
    rect(x + 1 + i, top, 1, 2, 'ff9c4e');
  }
  rect(x - 2, 42, 4, 3, 'ffbc68');
  for (let j = 0; j < 4; j++) {
    const y = 76 + j * 24;
    rect(x - 18, y, 36, 24, '153f45');
    rect(x - 16, y + 1, 23, 21, '34706a');
    rect(x + 7, y + 2, 9, 20, '215359');
    rect(x - 20, y, 40, 4, '204b4b');
    rect(x - 20, y, 28, 2, '88afa0');
    rect(x - 20, y + 4, 40, 2, '102f39');
    rect(x - 13, y + 9, 17, 8, '123841');
    rect(x - 12, y + 10, 15, 5, 'ed783b');
    rect(x - 12, y + 10, 14, 3, 'ffcb68');
    rect(x - 12, y + 10, 13, 1, 'fff3a7');
    for (let i = 0; i < 3; i++) rect(x + 9 + i * 3, y + 10, 1, 5, '0d353d');
    for (let i = 0; i < 4; i++) rect(x - 12 + i * 4, y + 19, 2, 1, i === 0 ? 'ffb860' : '97ddd3');
    rect(x - 18, y + 3, 2, 20, '679689');
  }
  rect(x - 23, 171, 46, 4, '0e3940');
  rect(x - 22, 169, 44, 2, '51877a');
  rect(x - 12, 70, 24, 6, '204b4b');
  rect(x - 11, 70, 18, 2, '91bca3');
  rect(x - 7, 66, 10, 4, 'ed8646');
  rect(x - 6, 66, 8, 2, 'ffde88');
  for (let i = 0; i < 8; i++) rect(421 + rnd(54), 212 + i * 2, 2 + rnd(9), 1, '529689');
  for (let i = 0; i < 4; i++) {
    pine(317 + i * 7, 215, 36 + rnd(27), '225b59', '398173');
    pine(600 + i * 9, 196, 57 + rnd(26), '205452', '337461');
  }
  rock(287, 213, 95, 270);
  rock(550, 191, 107, 270);
  for (const [xx, yy, h] of [
    [305, 213, 83],
    [319, 213, 50],
    [339, 212, 29],
    [599, 190, 47],
    [620, 190, 96],
    [643, 190, 72]
  ])
    pine(xx, yy, h, '123f43', '246354');
  function player(x, y, coat, shine) {
    rect(x - 5, y - 5, 4, 6, '102f38');
    rect(x + 2, y - 5, 4, 6, '102f38');
    rect(x - 6, y - 12, 12, 9, '15343a');
    rect(x - 4, y - 11, 8, 7, coat);
    rect(x - 7, y - 10, 3, 6, coat);
    rect(x + 5, y - 10, 3, 6, coat);
    rect(x - 6, y - 22, 13, 11, '113b3f');
    rect(x - 4, y - 24, 10, 3, '113b3f');
    rect(x - 5, y - 21, 11, 8, coat);
    rect(x - 3, y - 23, 8, 5, coat);
    rect(x - 4, y - 22, 8, 2, shine);
    rect(x - 3, y - 19, 8, 5, '123d45');
    rect(x - 1, y - 18, 1, 2, 'fff5be');
    rect(x + 3, y - 18, 1, 2, 'fff5be');
    rect(x - 4, y - 12, 10, 2, shine);
    rect(x - 8, y - 11, 4, 2, shine);
  }
  player(364, 210, 'ef6d33', 'ffca64');
  player(570, 188, '42bbac', 'abf5c9');
  for (let i = 0; i < 25; i++) {
    pine(220 + rnd(130), 285, 31 + rnd(44), '0e383d', '1b544c');
    pine(578 + rnd(66), 288, 39 + rnd(50), '0e353b', '1b534c');
  }
  for (let x = 300; x < 640; x++) {
    const y = 257 + Math.round(Math.sin(x / 34) * 9 + Math.cos(x / 12) * 4);
    if (x % 4 === 0) pine(x, y + 10, 11 + rnd(13), '1a5350');
    rect(x, y + rnd(5), 1, 36, '0c383c');
  }

  if (night) {
    function glow(x, y, radius, light) {
      for (let dy = -radius; dy <= radius; dy++) {
        for (let dx = -radius; dx <= radius; dx++) {
          const a = Math.max(0, 1 - Math.hypot(dx, dy) / radius) ** 2;
          const p = (y + dy) * (width * 3 + 1) + 1 + (x + dx) * 3;
          for (let channel = 0; channel < 3; channel++)
            data[p + channel] = Math.min(255, data[p + channel] + a * light[channel]);
        }
      }
    }
    glow(519, 78, 72, [42, 66, 71]);
    glow(450, 43, 14, [146, 55, 18]);
    for (let j = 0; j < 4; j++) glow(445, 88 + 24 * j, 22, [128, 57, 10]);
    for (let i = 0; i < 27; i++) {
      const x = 302 + rnd(325),
        y = 137 + rnd(112);
      if (Math.abs(x - 450) < 29) continue;
      rect(x, y, 1, 1, 'ffef9e');
      glow(x, y, 6, [70, 51, 9]);
    }
  }

  function chunk(tag, payload) {
    const bytes = Buffer.alloc(payload.length + 12);
    bytes.writeUInt32BE(payload.length);
    bytes.write(tag, 4);
    payload.copy(bytes, 8);
    bytes.writeUInt32BE(crc32(bytes.subarray(4, -4)), bytes.length - 4);
    return bytes;
  }
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width);
  head.writeUInt32BE(height, 4);
  head[8] = 8;
  head[9] = 2;
  return Buffer.concat([
    Buffer.from('89504e470d0a1a0a', 'hex'),
    chunk('IHDR', head),
    chunk('IDAT', deflateSync(data)),
    chunk('IEND', Buffer.alloc(0))
  ]);
}
