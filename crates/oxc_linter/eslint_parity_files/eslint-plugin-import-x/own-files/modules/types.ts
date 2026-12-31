export type A = 1;
export interface B {}
export enum C { a }
export namespace D { export const x = 1; export type T = 1; export namespace E { export const y = 1; } }
export declare const F: 1;
export declare function G(): void;
export abstract class H {}
export type { A as I };
export { type B as J, C as K };
export type { A as L } from './types-from';
export { type A as M } from './types-from';
export type * from './types-from';
export type * as N from './types-from';
