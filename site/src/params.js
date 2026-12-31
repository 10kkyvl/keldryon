import { defineParams } from '@sveltejs/kit/params';

export const params = defineParams({
  locale: (value) => (value === 'ru' ? value : undefined),
  // Keep /docs/api/ out of the optional language and RPC route.
  rpc: (value) => (value.includes('.') ? value : undefined)
});
