// The part of `@typescript-eslint/types` that recorded cases use, so that `cargo test` needs no npm
// packages. Taken from typescript-eslint, see ../../../@typescript-eslint__eslint-plugin/LICENSE.

export declare type SourceType = 'commonjs' | 'module' | 'script';

export declare enum AST_NODE_TYPES {
  Identifier = 'Identifier',
  Program = 'Program',
}
export declare namespace TSESTree {
  interface Identifier {
    type: AST_NODE_TYPES.Identifier;
    name: string;
  }
  interface Program {
    type: AST_NODE_TYPES.Program;
    body: Node[];
  }
  type Node = Identifier | Program;
}
