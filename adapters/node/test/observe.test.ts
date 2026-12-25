import { test } from 'node:test';
import assert from 'node:assert/strict';
import { wicketgate } from '../src/index.js';
import { mockReq, MockRes } from './harness.js';

test('observe mode never blocks, even when flooded far past capacity', () => {
  const gate = wicketgate({
    mode: 'observe',
    capacity: 1,
    secret: 'test-secret',
    cost: () => 'expensive',
  });

  const held: MockRes[] = [];
  const N = 6;
  for (let i = 0; i < N; i++) {
    const res = new MockRes();
    let admitted = false;
    // Hold every request in flight (handler never ends) so the gate is well
    // past capacity for requests 2..N.
    gate(mockReq(`/page/${i}`), res, () => {
      admitted = true;
    });
    assert.equal(admitted, true, `request ${i} should be admitted in observe mode`);
    assert.notEqual(res.statusCode, 503, `request ${i} must not get a 503`);
    held.push(res);
  }

  const s = gate.stats();
  assert.equal(s.gated, 0, 'nothing is ever gated in observe mode');
  assert.equal(s.wouldGate, N - 1, 'all requests past the first would have been gated');
  assert.equal(s.inflight, N, 'every request is still in flight');
  assert.equal(s.admitted, N);

  // Draining the held requests brings inflight back to zero.
  for (const res of held) res.end('done');
  assert.equal(gate.stats().inflight, 0);
});

test('observe mode records would-gate counts while still learning route cost', () => {
  const gate = wicketgate({ mode: 'observe', capacity: 1, secret: 's', cost: () => 'expensive' });

  // One in-flight request occupies the budget.
  const slow = new MockRes();
  gate(mockReq('/a'), slow, () => {});
  // A second, over budget, would be gated but is admitted and measured.
  const second = new MockRes();
  gate(mockReq('/a'), second, () => second.end('ok'));

  assert.equal(gate.stats().wouldGate, 1);
  assert.equal(gate.stats().gated, 0);
  // The completed second request contributed a cost sample for its route.
  assert.ok(gate.stats().routes['GET /a']);
  assert.equal(gate.stats().routes['GET /a']?.samples, 1);

  slow.end();
});
