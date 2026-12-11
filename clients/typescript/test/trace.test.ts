import assert from 'node:assert/strict';
import { test } from 'node:test';
import { TraceRecorder } from 'withsay';

test('calls are ordered by start; unended calls are pending; errors kept', () => {
  const r = new TraceRecorder();
  r.start('b', 'get_order', '{"order_id":"A-17"}');
  r.start('a', 'refund_order', { order_id: 'A-17' }, { agent: 'sub', effect: 'write' });
  r.start('c', 'send_email', {});
  r.end('a', { error: 'card declined' });
  r.end('b', { result: { id: 'A-17' } });
  const t = r.snapshot();
  assert.equal(t.coverage, 'full');
  assert.deepEqual(
    t.calls.map((c) => [c.seq, c.id, c.tool, c.pending, c.error]),
    [
      [0, 'b', 'get_order', false, null],
      [1, 'a', 'refund_order', false, 'card declined'],
      [2, 'c', 'send_email', true, null],
    ],
  );
  assert.deepEqual(t.calls[0]!.args, { order_id: 'A-17' });
  assert.deepEqual(t.calls[0]!.result, { id: 'A-17' });
  assert.equal(t.calls[1]!.agent, 'sub');
  assert.equal(t.calls[1]!.effect, 'write');
  assert.equal(t.calls[2]!.result, null);
});

test('strings over 4096 chars are cut and flagged; the recorder keeps the original', () => {
  const r = new TraceRecorder();
  r.start('a', 'read_file', { path: 'x' });
  r.end('a', { result: { body: 'y'.repeat(5000), n: [1, 'z'.repeat(10)] } });
  r.start('b', 'write_file', { content: 'ok' });
  const t = r.snapshot();
  assert.equal((t.calls[0]!.result as any).body.length, 4096);
  assert.deepEqual((t.calls[0]!.result as any).n, [1, 'zzzzzzzzzz']);
  assert.deepEqual([t.calls[0]!.truncated, t.calls[1]!.truncated], [true, false]);
  assert.equal((r.snapshot().calls[0]!.result as any).body.length, 4096);
  assert.ok(JSON.stringify(r.snapshot()).length < 6000);
});

test('markPartial; over 5000 calls keeps the newest and is partial', () => {
  const r = new TraceRecorder();
  for (let i = 0; i < 5002; i++) r.start(String(i), 't', {});
  const t = r.snapshot();
  assert.equal(t.calls.length, 5000);
  assert.equal(t.calls[0]!.seq, 2);
  assert.equal(t.coverage, 'partial');
  const p = new TraceRecorder();
  p.markPartial();
  assert.equal(p.snapshot().coverage, 'partial');
});

test('an end without a start records the call', () => {
  const r = new TraceRecorder();
  r.end('x', { result: 'done', tool: 'Write' });
  assert.deepEqual(r.snapshot().calls.map((c) => [c.tool, c.pending, c.result]), [['Write', false, 'done']]);
});

test('the trace stays under the byte budget by dropping the oldest calls', () => {
  const r = new TraceRecorder();
  for (let i = 0; i < 2000; i++) {
    r.start(String(i), 't', {});
    r.end(String(i), { result: 'x'.repeat(4000) });
  }
  const t = r.snapshot();
  assert.equal(t.coverage, 'partial');
  assert.ok(t.calls.length < 2000 && t.calls.length > 1000);
  assert.equal(t.calls.at(-1)!.seq, 1999);
  assert.ok(Buffer.byteLength(JSON.stringify(t)) < 8 * 1024 * 1024);
});
