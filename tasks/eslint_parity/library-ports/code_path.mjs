/**
 * What ESLint's code path analysis tells a rule, in the words of `port_cases/code_path.rs`.
 *
 * `library-ports.mjs` calls it. The dialect `react` asks the copy of the analysis that
 * `eslint-plugin-react-hooks` ships.
 */
import { readdirSync, readFileSync } from "node:fs";
import Module from "node:module";
import { dirname, join } from "node:path";
import * as typescriptParser from "@typescript-eslint/parser";
import { Linter } from "eslint";
import { readsAsName } from "../reads-as-name.mjs";

const ROOT = join(import.meta.dirname, "..");

// #region The copy of `eslint-plugin-react-hooks`

let vendored;
/** Loads the bundle of the plugin, which keeps its analyzer to itself, and lets it out. */
function reactAnalyzer() {
  if (vendored) return vendored;
  const file = join(ROOT, "node_modules/eslint-plugin-react-hooks/cjs/eslint-plugin-react-hooks.development.js");
  const source = readFileSync(file, "utf8");
  const patched = source.replace("module.exports = plugin;", "module.exports = plugin; module.exports.CodePathAnalyzer = CodePathAnalyzer;");
  if (patched === source) throw new Error("the bundle of eslint-plugin-react-hooks has another shape now");
  const bundle = new Module(file);
  bundle.filename = file;
  bundle.paths = Module._nodeModulePaths(dirname(file));
  bundle._compile(patched, file);
  return (vendored = bundle.exports.CodePathAnalyzer);
}

// #endregion

// #region The log

const PROBED = new Set(["Program", "FunctionDeclaration", "FunctionExpression", "ArrowFunctionExpression", "StaticBlock", "PropertyDefinition", "BlockStatement", "ExpressionStatement", "IfStatement", "ReturnStatement", "ThrowStatement", "BreakStatement", "ContinueStatement", "SwitchStatement", "SwitchCase", "TryStatement", "CatchClause", "WhileStatement", "DoWhileStatement", "ForStatement", "ForInStatement", "ForOfStatement", "LabeledStatement", "VariableDeclaration", "VariableDeclarator", "CallExpression", "NewExpression", "ConditionalExpression", "LogicalExpression", "AssignmentExpression", "AwaitExpression", "YieldExpression", "UpdateExpression", "UnaryExpression", "BinaryExpression", "ArrayExpression", "ObjectExpression", "SequenceExpression", "ImportExpression", "MemberExpression", "Literal"]);
/** The body of a function is a node of its own in ESTree only. */
const isProbed = (node) => PROBED.has(node.type) && !(node.type === "BlockStatement" && /Function/.test(node.parent?.type) && node.parent.body === node);
const startOf = (node) => (node.type === "Program" ? 0 : node.range[0]);

/** A rule that writes down what the analysis tells it. */
function recorder(isReact, log) {
  const names = new Map();
  const name = (segment) => {
    if (!names.has(segment)) names.set(segment, `s${names.size}`);
    return names.get(segment);
  };
  const list = (segments) => segments.map(name).join(",");
  /** The open code paths, each with the segments that have started and not ended. */
  const paths = [];
  /** What a walk visits, leaving out what only every third segment leads to, as the port does. */
  const walked = (codePath, options) => {
    const visited = [];
    codePath.traverseSegments(options, (segment, controller) => {
      const own = name(segment);
      visited.push(`${own}<${list(segment.prevSegments)}`);
      if (Number(own.slice(1)) % 3 === 2) controller.skip();
    });
    return visited.join(" ");
  };
  const events = {
    onCodePathStart(codePath, node) {
      paths.push({ codePath, started: new Set(), dead: new Set() });
      log.push(`path ${PROBED.has(node.type) ? node.type : "?"}@${startOf(node)}`);
    },
    onCodePathEnd(codePath) {
      const mark = (segments) => segments.map((segment) => `${name(segment)}${segment.reachable ? "" : "!"}`).join(",");
      const initial = name(codePath.initialSegment);
      const returned = mark(codePath.returnedSegments);
      const thrown = mark(codePath.thrownSegments);
      const all = mark(codePath.finalSegments);
      log.push(`initial ${initial} returned ${returned} thrown ${thrown} final ${all}`);
      const queue = [codePath.initialSegment];
      for (let index = 0; index < queue.length; index++) {
        const segment = queue[index];
        const own = name(segment);
        const next = list(segment.nextSegments);
        log.push(` ${own} next ${next} prev ${list(segment.prevSegments)} all ${list(segment.allPrevSegments)}`);
        for (const following of segment.nextSegments) if (!queue.includes(following)) queue.push(following);
      }
      // The rules of Hooks never walk a path
      if (!isReact) log.push(`walk ${walked(codePath, {})}`);
      paths.pop();
      log.push("end");
    },
    onCodePathSegmentStart(segment) {
      paths.at(-1)?.started.add(segment);
      const own = name(segment);
      log.push(`+${own} after ${list(segment.prevSegments)}`);
    },
    onCodePathSegmentEnd(segment) {
      paths.at(-1)?.started.delete(segment);
      log.push(`-${name(segment)}`);
    },
    onUnreachableCodePathSegmentStart(segment) {
      paths.at(-1)?.dead.add(segment);
    },
    onUnreachableCodePathSegmentEnd(segment) {
      paths.at(-1)?.dead.delete(segment);
    },
    onCodePathSegmentLoop(from, to) {
      // The rules of Hooks never ask about loops
      if (isReact) return;
      log.push(`loop ${walked(paths.at(-1).codePath, { first: to, last: from })}`);
    },
  };
  const probe = (mark, node) => {
    if (!isProbed(node)) return;
    const { started, dead } = paths.at(-1) ?? { started: new Set(), dead: new Set() };
    const reachable = [...started].map(name).sort().join(",");
    log.push(`${mark}${node.type}@${startOf(node)} ${reachable}${isReact ? "" : ` dead ${dead.size} ${started.size > 0}`}`);
  };
  return { events, probe };
}

const rules = (isReact, log) => ({
  create: () => {
    const { events, probe } = recorder(isReact, log);
    if (!isReact) return { ...events, "*": (node) => probe(">", node), "*:exit": (node) => probe("<", node) };
    const CodePathAnalyzer = reactAnalyzer();
    const analyzer = new CodePathAnalyzer(events);
    return {
      "*": (node) => {
        analyzer.enterNode(node);
        probe(">", node);
      },
      "*:exit": (node) => analyzer.leaveNode(node),
    };
  },
});

const linter = new Linter();

/** @returns The log, or `undefined` if the parser refuses the program. */
export function want({ code, type, dialect }) {
  const log = [];
  const config = {
    // Without the extension ESLint leaves a TypeScript file out
    files: ["**/*.{js,ts}"],
    plugins: { p: { rules: { log: rules(dialect === "react", log) } } },
    rules: { "p/log": "error" },
    languageOptions: { sourceType: type === "script" ? "script" : "module", ...(type === "ts" && { parser: typescriptParser }) },
    linterOptions: { noInlineConfig: true },
  };
  const messages = linter.verify(code, config, { filename: type === "ts" ? "file.ts" : "file.js" });
  if (messages.some((message) => message.fatal)) return undefined;
  // No input has a variable with this name, so the parser read `yield` in a place that has none
  if (type === "ts" && readsAsName("yield", code, { sourceType: "module" })) return undefined;
  if (messages.length > 0) throw new Error(`ESLint did not run the rule: ${messages[0].message}`);
  return log.map((line) => `${line}\n`).join("");
}

// #endregion

// #region Inputs

/** Programs whose only source of an error inside `try` is one name, and other rare places. */
const WRITTEN = [
  "try { declare function d(): void; } catch { f(); } g();",
  "try { function d() {} } catch { f(); } g();",
  "try { class C {} } catch { f(); } g();",
  "try { abstract class C { abstract p: number; } } catch { f(); } g();",
  "try { abstract class C { abstract m(): void; } } catch { f(); } g();",
  "try { const { p: [x = f()] } = b; } catch {} g();",
  "try { const { p } = []; f(); } catch {} g();",
  "try { ({ m() {} }); f(); } catch {} g();",
  "try { ({ get m() { return 1; } }); f(); } catch {} g();",
  "try { ({ p: q.r } = []); f(); } catch {} g();",
  "try { [] = []; x = {}; f(); } catch {} g();",
  "class C { #p; m(o) { o?.#p; o.a?.#p.q(f()); g(); } }",
  "class C { #p; m(o) { try { this.#p; } catch { f(); } return o?.#p ?? g(); } }",
  "while (null) { f(); } g();",
  "a?.b[c]; f(); a?.[b].c[d]?.[e]; g();",
  "class C { #p; m(o) { o?.a.#p; o?.a[b].#p; g(); } }",
];

export function seeds() {
  const written = WRITTEN.map((code) => ({ code, type: "ts", dialect: "eslint" }));
  const folder = join(ROOT, "originals/eslint/tests/fixtures/code-path-analysis");
  return written.concat(readdirSync(folder).sort().flatMap((file) => {
    const code = readFileSync(join(folder, file), "utf8").replaceAll(/\/\*[\s\S]*?\*\//g, "").trim();
    return [{ code, type: "script", dialect: "eslint" }, { code, type: "script", dialect: "react" }];
  }));
}

/** A random program with every kind of control flow. */
function program(random, typescript) {
  const { below, pick, chance, some } = random;
  let names = 0;
  const id = () => pick(["a", "b", "c"]);
  const literal = () => pick(["true", "false", "0", "1", "null", '""', '"x"', "1n", "0n", "/r/", "NaN"]);

  /** What the code around allows. */
  const inner = (context, change) => ({ ...context, ...change });

  const pattern = (context, depth) => pick([
    () => id(),
    () => `[${id()} = ${expression(context, depth - 1)}]`,
    () => `{ ${id()} = ${expression(context, depth - 1)} }`,
    () => `{ [${expression(context, depth - 1)}]: ${id()} = ${expression(context, depth - 1)} }`,
  ])();

  function expression(context, depth) {
    if (depth <= 0) return pick([literal, id, () => `f${names++}()`, () => `f${names++}()`, id])();
    const next = () => expression(context, depth - 1);
    const argumentList = () => some(2, next).join(", ");
    const choices = [
      literal, id,
      () => `f${names++}(${argumentList()})`,
      () => `(${next()} && ${next()})`,
      () => `(${next()} || ${next()})`,
      () => `(${next()} ?? ${next()})`,
      () => `(${next()} ? ${next()} : ${next()})`,
      () => `(${id()} ${pick(["=", "&&=", "||=", "??=", "+="])} ${next()})`,
      () => `${id()}${pick(["", "?."])}${pick([".p", "", ".p.q"])}`.replace(/\?\.$/, "?.p"),
      () => `${id()}?.[${next()}]`,
      () => `${id()}?.(${argumentList()})`,
      () => `${id()}?.p?.(${argumentList()}).q?.[${next()}]`,
      () => `${next()}.p`,
      () => `${next()}[${next()}]`,
      () => `new ${id()}(${argumentList()})`,
      () => `(${next()}, ${next()})`,
      () => `[${some(3, next).join(", ")}]`,
      () => `({ p: ${next()}, [${next()}]: ${next()}, ${id()}, ...${next()} })`,
      () => `(${pick(["!", "-", "typeof ", "void "])}${next()})`,
      () => `${id()}${pick(["++", "--"])}`,
      () => `(${next()} ${pick(["+", "==", "in", "instanceof"])} ${next()})`,
      () => `import(${next()})`,
      () => `\`\${${next()}}\``,
      () => `([${id()} = ${next()}] = ${next()})`,
      () => `({ ${id()} = ${next()}, p: ${id()}.q = ${next()}, ...${id()} } = ${next()})`,
      () => `((${some(2, () => pattern(context, depth)).join(", ")}) => ${next()})`,
      () => `(function () {${block(inner(context, { labels: [], loop: false, switch: false, function: true, generator: false, async: false }), depth - 1)}})`,
      () => `(class { p = ${next()}; static q = ${next()}; [${next()}]() {} static { ${statement(inner(context, { labels: [], loop: false, switch: false, function: false, generator: false, async: false }), depth - 1)} } })`,
      () => `(class { #p; m(o) { return ${pick(["o?.#p", "o.a?.#p", "o?.#p.q", "this.#p"])} ${pick(["&&", "??"])} ${next()}; } })`,
    ];
    if (context.generator) choices.push(() => `(yield ${next()})`, () => `(yield* ${next()})`);
    if (context.async) choices.push(() => `(await ${next()})`);
    if (typescript) choices.push(() => `(${next()} as any)`, () => `${id()}!.p`, () => `(${next()} satisfies any)`);
    return pick(choices)();
  }

  const test = (context, depth) => (chance(30) ? literal() : expression(context, depth - 1));

  function block(context, depth) {
    return some(depth <= 0 ? 1 : 3, () => statement(context, depth - 1)).join(" ");
  }

  function loop(context, depth, label) {
    const body = () => {
      const inside = inner(context, { loop: true, loopLabels: label ? [...context.loopLabels, label] : context.loopLabels });
      return chance(70) ? `{ ${block(inside, depth)} }` : statement(inside, depth - 1);
    };
    const part = (make) => (chance(65) ? make() : "");
    return pick([
      () => `while (${test(context, depth)}) ${body()}`,
      () => `do ${body()} while (${test(context, depth)});`,
      () => `for (${part(() => (chance(50) ? `let ${id()} = ${expression(context, depth - 1)}` : expression(inner(context, {}), 0)))}; ${part(() => test(context, depth))}; ${part(() => expression(context, depth - 1))}) ${body()}`,
      () => `for (${pick(["const", "let", "var"])} ${pattern(context, depth)} of ${expression(context, depth - 1)}) ${body()}`,
      () => `for (${pick([id(), `${id()}.p`, `[${id()} = ${expression(context, depth - 1)}]`, `var ${id()}`])} ${pick(["of", "in"])} ${expression(context, depth - 1)}) ${body()}`,
    ])();
  }

  function statement(context, depth) {
    if (depth <= 0) return pick([() => `f${names++}();`, () => `f${names++}();`, () => jump(context), () => ";", () => `${id()};`])();
    const next = () => statement(context, depth - 1);
    const braces = () => `{ ${block(context, depth)} }`;
    const functionContext = (generator, async) => inner(context, { labels: [], loopLabels: [], loop: false, switch: false, function: true, generator, async });
    const choices = [
      () => `${expression(context, depth)};`,
      () => `${expression(context, depth)};`,
      () => `if (${test(context, depth)}) ${chance(70) ? braces() : next()}`,
      () => `if (${test(context, depth)}) ${braces()} else ${chance(70) ? braces() : next()}`,
      () => loop(context, depth),
      () => loop(context, depth),
      () => {
        const label = `L${names++}`;
        const labelled = inner(context, { labels: [...context.labels, label] });
        return `${label}: ${chance(60) ? loop(labelled, depth, label) : chance(50) ? `{ ${block(labelled, depth)} }` : statement(labelled, depth - 1)}`;
      },
      () => {
        const inside = inner(context, { switch: true });
        const cases = some(4, () => `case ${chance(30) ? literal() : expression(context, depth - 1)}: ${chance(30) ? "" : block(inside, depth)}`);
        if (chance(60)) cases.splice(below(cases.length + 1), 0, `default: ${chance(30) ? "" : block(inside, depth)}`);
        return `switch (${expression(context, depth - 1)}) { ${cases.join(" ")} }`;
      },
      () => {
        const handler = chance(75) ? `catch ${chance(50) ? `(${pattern(context, depth)}) ` : ""}${braces()}` : "";
        const finalizer = !handler || chance(50) ? `finally ${braces()}` : "";
        return `try ${braces()} ${handler} ${finalizer}`;
      },
      () => `try ${braces()} ${pick([`catch ${braces()}`, `finally ${braces()}`, `catch ${braces()} finally ${braces()}`])}`,
      () => jump(context),
      () => jump(context),
      braces,
      () => `${pick(["var", "let"])} ${pattern(context, depth)} = ${expression(context, depth - 1)};`,
      () => {
        const [generator, async] = [chance(25), chance(25)];
        return `${async ? "async " : ""}function${generator ? "*" : ""} g${names++}(${chance(30) ? `${id()} = ${expression(context, depth - 1)}` : ""}) { ${block(functionContext(generator, async), depth)} }`;
      },
      () => `class C${names++} ${chance(20) ? `extends ${expression(context, depth - 1)} ` : ""}{ p = ${expression(functionContext(false, false), depth - 1)}; q = () => ${expression(functionContext(false, false), depth - 1)}; static { ${block(inner(functionContext(false, false), { function: false }), depth)} } m() { ${block(functionContext(false, false), depth)} } }`,
    ];
    if (typescript) choices.push(() => `enum E${names++} { a = ${expression(inner(context, { async: false, generator: false }), 1)} }`, () => `declare function d${names++}(${chance(50) ? `${id()}: any` : ""}): void;`, () => `function o${names}(${id()}?: any): void; function o${names++}() {}`, () => `abstract class A${names++} { abstract ${id()}: number; abstract ${id()}(): void; declare ${id()}: string; }`, () => `interface I${names++} { ${id()}: ${id()}; }`, () => `type T${names++}<${id()}> = ${id()};`, () => `namespace N${names++} { ${block(inner(context, { labels: [], loopLabels: [], loop: false, switch: false, function: false, generator: false, async: false }), depth)} }`);
    return pick(choices)();
  }

  function jump(context) {
    const choices = [() => `throw ${chance(50) ? literal() : `f${names++}()`};`];
    if (context.function) choices.push(() => `return${chance(50) ? ` ${literal()}` : ""};`, () => `return f${names++}();`);
    if (context.loop || context.switch) choices.push(() => "break;", () => "break;");
    if (context.loop) choices.push(() => "continue;", () => "continue;");
    if (context.labels.length > 0) choices.push(() => `break ${pick(context.labels)};`);
    if (context.loopLabels.length > 0) choices.push(() => `continue ${pick(context.loopLabels)};`);
    return pick(choices)();
  }

  const top = { labels: [], loopLabels: [], loop: false, switch: false, function: false, generator: false, async: false };
  if (chance(55)) {
    const [generator, async] = [chance(20), chance(20)];
    const context = inner(top, { function: true, generator, async });
    return `${async ? "async " : ""}function${generator ? "*" : ""} main(a, b, c) { ${some(4, () => statement(context, 3), 1).join(" ")} }`;
  }
  return some(3, () => statement(top, 3), 1).join(" ");
}

export function generate(random) {
  const type = random.pick(["module", "module", "module", "script", "ts"]);
  return { code: program(random, type === "ts"), type, dialect: random.chance(25) ? "react" : "eslint" };
}

// #endregion
