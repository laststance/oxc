declare function a(): void;
declare namespace a { const b: 1; }
/** @deprecated gone */
export = a;
