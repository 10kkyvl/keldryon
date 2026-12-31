export const base = '/keldryon';
export const origin = 'https://10kkyvl.github.io';
export const repo = 'https://github.com/10kkyvl/keldryon';
export const root = (ru) => base + (ru ? '/ru' : '');
export const guide = (id, ru = false) => root(ru) + '/docs/' + (id ? id + '/' : '');
export const operation = (name, ru = false) => root(ru) + '/api/' + name + '/';
