#!/usr/bin/env node
'use strict';
// Command-line wrapper around the WebAssembly build. Same commands and output as the native binary.

const fs = require('fs');
const path = require('path');
const readline = require('readline');
const { run, mcpMessage } = require('../index.js');

function writeFiles(files) {
  for (const f of files) {
    const dir = path.dirname(f.path);
    if (dir && dir !== '.') fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(f.path, f.data);
  }
}

function readIfFile(p, files) {
  if (p === '-') {
    files['-'] = fs.readFileSync(0, 'utf8');
  } else {
    try {
      if (fs.statSync(p).isFile()) files[p] = fs.readFileSync(p, 'utf8');
    } catch (_) {
      // missing files are reported by tinyeda itself
    }
  }
}

// The input file is the second positional argument (after the command), as in the native parser.
function inputFile(args) {
  const takesValue = new Set(['-o', '--out', '--format', '-f']);
  const pos = [];
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    if (a === '--json' || a === '-h' || a === '--help' || a === '-V' || a === '--version') continue;
    if (takesValue.has(a)) { i++; continue; }
    if (a.startsWith('--') && a.length > 2) { if (!a.includes('=')) i++; continue; }
    pos.push(a);
  }
  return pos[1];
}

function mcp() {
  const rl = readline.createInterface({ input: process.stdin, terminal: false });
  rl.on('line', (line) => {
    const files = {};
    try {
      const msg = JSON.parse(line);
      const p = msg && msg.params && msg.params.arguments && msg.params.arguments.path;
      if (msg.method === 'tools/call' && typeof p === 'string') readIfFile(p, files);
    } catch (_) {
      // the module answers malformed JSON with a parse error
    }
    const r = mcpMessage(line, files);
    try {
      writeFiles(r.files);
    } catch (e) {
      process.stderr.write(`tinyeda mcp: cannot write: ${e.message}\n`);
    }
    if (r.line !== null) process.stdout.write(r.line + '\n');
  });
}

const args = process.argv.slice(2);
if (args[0] === 'mcp') {
  mcp();
} else {
  const files = {};
  const f = inputFile(args);
  if (f !== undefined && args[0] !== 'parts') readIfFile(f, files);
  const r = run(args, files);
  let code = r.code;
  try {
    writeFiles(r.files);
  } catch (e) {
    process.stderr.write(`error: cannot write ${e.message}\n`);
    code = 2;
  }
  if (r.stdout) process.stdout.write(r.stdout);
  if (r.stderr) process.stderr.write(r.stderr);
  process.exitCode = code;
}
