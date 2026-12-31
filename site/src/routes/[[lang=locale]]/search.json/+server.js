import { json } from '@sveltejs/kit';
import { searchIndex } from '../../../lib/server/content.js';
export const prerender = true;
export const entries = () => [{}, { lang: 'ru' }];
export const GET = ({ params }) => json(searchIndex(params.lang === 'ru'));
