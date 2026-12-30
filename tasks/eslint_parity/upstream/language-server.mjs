/**
 * Runs one editor session against `oxlint --lsp` and returns everything the server sent.
 *
 * `run.mjs` calls it for each side, so two servers can be compared like two CLI runs.
 */
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const LANGUAGES = {
  ".js": "javascript", ".mjs": "javascript", ".cjs": "javascript", ".jsx": "javascriptreact", ".ts": "typescript",
  ".mts": "typescript", ".cts": "typescript", ".tsx": "typescriptreact", ".vue": "vue", ".svelte": "svelte", ".astro": "astro",
};
const WHOLE_FILE = { start: { line: 0, character: 0 }, end: { line: 100_000, character: 0 } };
/** An editor that asks for diagnostics, and one that waits for the server to send them. */
const CAPABILITIES = {
  pull: { textDocument: { diagnostic: {} }, workspace: { diagnostics: { refreshSupport: true }, applyEdit: true } },
  push: { workspace: { applyEdit: true } },
};
const TIMEOUT = 120_000;

/** Splits the byte stream into messages, which LSP frames with a `Content-Length` header. */
function readMessages(stream, onMessage) {
  let buffer = Buffer.alloc(0);
  stream.on("data", (chunk) => {
    buffer = Buffer.concat([buffer, chunk]);
    for (;;) {
      const headerEnd = buffer.indexOf("\r\n\r\n");
      if (headerEnd < 0) return;
      const length = Number(/Content-Length: (\d+)/i.exec(buffer.subarray(0, headerEnd).toString())[1]);
      if (buffer.length < headerEnd + 4 + length) return;
      onMessage(JSON.parse(buffer.subarray(headerEnd + 4, headerEnd + 4 + length).toString()));
      buffer = buffer.subarray(headerEnd + 4 + length);
    }
  });
}

/**
 * @param command - The binary and its leading arguments.
 * @param session - `files` to open, `mode` (`pull` or `push`) and the server `options`.
 * @returns The transcript as `stdout`, so a session looks like a finished CLI run.
 */
export function runSession([binary, ...args], { files, mode, options }, cwd, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(binary, [...args, "--lsp"], { cwd, env, stdio: ["pipe", "pipe", "pipe"] });
    const responses = [];
    const fromServer = [];
    const waiting = new Map();
    const stderr = [];
    let published = () => {};
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error(`language server session timed out in ${cwd}`));
    }, TIMEOUT);

    const send = (message) => {
      const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }));
      child.stdin.write(`Content-Length: ${body.length}\r\n\r\n`);
      child.stdin.write(body);
    };
    let id = 0;
    const request = (method, params) =>
      new Promise((done) => {
        id++;
        waiting.set(id, (message) => {
          responses.push({ method, result: message.result, error: message.error });
          done(message.result);
        });
        send({ id, method, params });
      });

    readMessages(child.stdout, (message) => {
      if (message.method === undefined) {
        waiting.get(message.id)(message);
        return;
      }
      fromServer.push({ method: message.method, params: message.params });
      if (message.method === "textDocument/publishDiagnostics") published();
      // Answer requests, or the server waits forever
      if (message.id !== undefined) {
        send({ id: message.id, result: message.method === "workspace/applyEdit" ? { applied: true } : null });
      }
    });
    child.stderr.on("data", (chunk) => stderr.push(chunk));
    child.on("error", reject);
    child.on("close", (code, signal) => {
      clearTimeout(timer);
      // Messages the server starts on its own have no fixed place between the responses
      const own = fromServer.map((message) => JSON.stringify(message, null, 1)).sort();
      const transcript = `${JSON.stringify(responses, null, 1)}\n${own.join("\n")}\n`;
      resolve({ exit: signal ?? code, stdout: Buffer.from(transcript), stderr: Buffer.concat(stderr) });
    });

    const workspaceUri = pathToFileURL(cwd).href;
    const session = async () => {
      await request("initialize", {
        processId: null, rootUri: null, capabilities: CAPABILITIES[mode], workspaceFolders: [{ uri: workspaceUri, name: "project" }],
        initializationOptions: [{ workspaceUri, options: options ?? null }],
      });
      send({ method: "initialized", params: {} });
      for (const file of files) {
        const uri = pathToFileURL(join(cwd, file)).href;
        const text = readFileSync(join(cwd, file), "utf8");
        const diagnose = async (notify) => {
          const arrived = new Promise((done) => (published = done));
          notify();
          if (mode === "pull") await request("textDocument/diagnostic", { textDocument: { uri } });
          else await arrived;
        };
        const languageId = LANGUAGES[/\.\w+$/.exec(file)[0]];
        await diagnose(() => send({ method: "textDocument/didOpen", params: { textDocument: { uri, languageId, version: 1, text } } }));
        for (const only of [undefined, ["quickfix"], ["source.fixAll.oxc"], ["source.fixAllDangerous.oxc"]]) {
          await request("textDocument/codeAction", { textDocument: { uri }, range: WHOLE_FILE, context: { diagnostics: [], only } });
        }
        await request("workspace/executeCommand", { command: "oxc.fixAll", arguments: [{ uri }] });
        await diagnose(() =>
          send({
            method: "textDocument/didChange",
            params: { textDocument: { uri, version: 2 }, contentChanges: [{ text: `debugger;\n${text}` }] },
          }),
        );
        await request("textDocument/codeAction", { textDocument: { uri }, range: WHOLE_FILE, context: { diagnostics: [] } });
        send({ method: "textDocument/didClose", params: { textDocument: { uri } } });
      }
      await request("shutdown");
      send({ method: "exit" });
      child.stdin.end();
    };
    session().catch(reject);
  });
}
