// Mark even the prerendered document in the correct language before hydration.
export function handle({ event, resolve }) {
  return resolve(event, {
    transformPageChunk: ({ html }) =>
      event.params.lang === 'ru' ? html.replace('<html lang="en"', '<html lang="ru"') : html
  });
}
