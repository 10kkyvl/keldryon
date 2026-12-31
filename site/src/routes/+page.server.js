import { fixture, methods, guides } from '../lib/server/content.js';
export function load() {
  return { fixture, count: methods.length, guides: guides.length - 1 };
}
