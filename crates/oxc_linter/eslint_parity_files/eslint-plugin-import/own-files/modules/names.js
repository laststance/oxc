const a = 1, b = 2;
export { a, b as c, a as default, a as 'x y', b as if };
export * as ns from './patterns.js';
export { d as e, default as f, 'x y' as g } from './names-from.js';
