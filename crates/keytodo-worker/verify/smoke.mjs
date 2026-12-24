// 起動中のサーバー(wrangler dev またはネイティブ)にMCPの全Toolを実行して確認する。
//   KEYTODO_MCP_TOKEN=... node verify/smoke.mjs http://localhost:8787
// ストレージに wasm- で始まるタスクを作成し、最後に削除する。
import assert from 'node:assert/strict';

const base = process.argv[2] ?? 'http://localhost:8787';
const token = process.env.KEYTODO_MCP_TOKEN;
const meta = {
  'io.modelcontextprotocol/protocolVersion': '2026-07-28',
  'io.modelcontextprotocol/clientCapabilities': {},
  'io.modelcontextprotocol/clientInfo': { name: 'smoke', version: '0' },
};
let id = 0;

async function rpc(method, params = {}, { legacy = false } = {}) {
  const headers = { 'content-type': 'application/json', accept: 'application/json, text/event-stream' };
  if (token) headers.authorization = `Bearer ${token}`;
  if (!legacy) {
    headers['mcp-protocol-version'] = '2026-07-28';
    headers['mcp-method'] = method;
    if (params.name) headers['mcp-name'] = params.name;
    params = { ...params, _meta: meta };
  }
  const response = await fetch(`${base}/mcp`, {
    method: 'POST',
    headers,
    body: JSON.stringify({ jsonrpc: '2.0', id: ++id, method, params }),
    signal: AbortSignal.timeout(20_000),
  });
  const text = await response.text();
  assert.equal(response.status, 200, text);
  return JSON.parse(text).result;
}

async function call(name, args, options) {
  const result = await rpc('tools/call', { name, arguments: args }, options);
  assert.equal(result.isError, false, JSON.stringify(result));
  return result.structuredContent;
}

const legacy = { legacy: true };
const initialized = await rpc(
  'initialize',
  { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'smoke', version: '0' } },
  legacy,
);
assert.equal(initialized.serverInfo.name, 'keytodo');
assert.equal((await rpc('tools/list', {}, legacy)).tools.length, 7);
assert.equal((await rpc('tools/list')).tools.length, 7);

const { task } = await call('create_task', { name: 'wasm-テスト', description: '本文', due: '2026-12-31' });
assert.equal((await call('get_task', { id: task.id })).description, '本文');
assert.equal((await call('update_task', { id: task.id, name: 'wasm-renamed' })).task.name, 'wasm-renamed');
await call('update_task', { id: task.id, description: 'new body' }, legacy);
assert.equal((await call('complete_task', { id: task.id })).task.status, 'archive');
assert.equal((await call('reopen_task', { id: task.id })).task.status, 'active');
assert.equal((await call('get_task', { id: task.id })).description, 'new body');
assert.equal((await call('delete_task', { id: task.id })).deleted, true);

const created = await Promise.all(Array.from({ length: 20 }, (_, i) => call('create_task', { name: `wasm-${i}` })));
try {
  // 既定の上限(100件)では、既存のタスクが多いと作成したものが切り捨てられる。
  const listed = (await call('list_tasks', { limit: 1_000_000 })).tasks.map((item) => item.id);
  assert.ok(created.every((item) => listed.includes(item.task.id)));
} finally {
  await Promise.all(created.map((item) => call('delete_task', { id: item.task.id })));
}

console.log('ok');
