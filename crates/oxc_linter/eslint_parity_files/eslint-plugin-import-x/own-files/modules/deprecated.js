/** @deprecated a gone */
export const a = 1;
/** @deprecated */
export const b = 1;
/**
 * @deprecated c gone
 */
export function c() {}
/** @deprecated d gone */
export class D {}
/** @deprecated default gone */
export default function e() {}
const f = 1, g = 1;
/** @deprecated list gone */
export { f, g };
export {
  /** @deprecated h gone */
  f as h,
};
/** @deprecated star gone */
export * as ns from './patterns.js';
export {
  /** @deprecated from gone */
  a as fromA,
} from './patterns.js';
// @deprecated line
export const i = 1;
/* @deprecated plain */
export const j = 1;
/** @deprecated far */


export const k = 1;
/** @deprecated first */
/** second */
export const l = 1;
/** @deprecated own */ export const m = 1, /** @deprecated in the list */ n = 1;
