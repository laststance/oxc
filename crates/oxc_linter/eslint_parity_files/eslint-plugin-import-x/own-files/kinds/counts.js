export default 1;
export * from './one.js';
export * as two from './one.js';
export { a, b as c };
export { d, e } from './one.js';
export const f = 1, { g, h: [i] } = {};
export function j() {}
export class k {}
const a = 1, b = 2;
