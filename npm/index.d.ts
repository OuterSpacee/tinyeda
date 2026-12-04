export interface OutFile { path: string; data: Buffer }
export interface RunResult { code: number; stdout: string; stderr: string; files: OutFile[] }
export interface Diagnostic { severity: string; code: string; line: number; col: number; message: string; fix: string }
export interface CheckResult { ok: boolean; parts?: number; nets?: number; diagnostics?: Diagnostic[]; errors?: Diagnostic[] }

/** Run a tinyeda command exactly like the native binary; input files are passed by name. */
export function run(args: string[], files?: Record<string, string>): RunResult;
/** Handle one MCP JSON-RPC message. `line` is null for notifications. */
export function mcpMessage(line: string, files?: Record<string, string>): { line: string | null; files: OutFile[] };
export function spec(): string;
export function check(source: string): CheckResult;
export function schematicSvg(source: string): string | null;
export function boardSvg(source: string): string | null;
export function simulate(source: string): RunResult;
export function build(source: string, dir?: string, name?: string): RunResult;
