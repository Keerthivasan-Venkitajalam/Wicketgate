import { test } from 'node:test';
import assert from 'node:assert/strict';
import { wicketgate } from '../src/index.js';
import { mockReq, MockRes } from './harness.js';

test('cookie: a fresh signed cookie is honored; an expired one is not', async () => {
  const gate = wicketgate({
    mode: 'protect',
    capacity: 1,
    secret: 's',
    cost: () => 'expensive',
    cookieTtlMs: 20,
  });

  // Occupy the slot, then force a 503 to obtain a real signed cookie.
  const slow = new MockRes();
  gate(mockReq('/a'), slow, () => {});
  const gated = new MockRes();
  gate(mockReq('/a'), gated, () => {});
  assert.equal(gated.statusCode, 503);
  const cookie = gated.cookiePair()!;
  assert.ok(cookie);

  // Immediately, the cookie makes the visitor a returning one -> passes.
  const soon = new MockRes();
  let soonAdmitted = false;
  gate(mockReq('/a', { cookie }), soon, () => {
    soonAdmitted = true;
    soon.end('ok');
  });
  assert.equal(soonAdmitted, true);

  // After the TTL elapses, the same cookie is no longer accepted.
  await new Promise((r) => setTimeout(r, 40));
  const later = new MockRes();
  let laterAdmitted = false;
  gate(mockReq('/a', { cookie }), later, () => {
    laterAdmitted = true;
  });
  assert.equal(laterAdmitted, false, 'expired cookie is treated as a stranger');
  assert.equal(later.statusCode, 503);

  slow.end();
});

test('cookie: a cookie signed with a different secret is rejected', () => {
  const issuer = wicketgate({ mode: 'protect', capacity: 1, secret: 'secret-one', cost: () => 'expensive' });
  const other = wicketgate({ mode: 'protect', capacity: 1, secret: 'secret-two', cost: () => 'expensive' });

  // Mint a valid cookie from the first gate.
  const s1 = new MockRes();
  issuer(mockReq('/a'), s1, () => {});
  const g1 = new MockRes();
  issuer(mockReq('/a'), g1, () => {});
  const cookie = g1.cookiePair()!;

  // Present it to a gate with a different secret, while that gate is over budget.
  const s2 = new MockRes();
  other(mockReq('/a'), s2, () => {});
  const foreign = new MockRes();
  let admitted = false;
  other(mockReq('/a', { cookie }), foreign, () => {
    admitted = true;
  });
  assert.equal(admitted, false, 'a cookie from another secret must not be trusted');
  assert.equal(foreign.statusCode, 503);

  s1.end();
  s2.end();
});

test('no secret: factory still works, warns once, and cookies verify in-process', () => {
  const warnings: string[] = [];
  const origWarn = console.warn;
  console.warn = (...args: unknown[]) => {
    warnings.push(args.join(' '));
  };
  try {
    const gate = wicketgate({ mode: 'protect', capacity: 1, cost: () => 'expensive' });
    const slow = new MockRes();
    gate(mockReq('/a'), slow, () => {});
    const gated = new MockRes();
    gate(mockReq('/a'), gated, () => {});
    const cookie = gated.cookiePair()!;
    const returning = new MockRes();
    let admitted = false;
    gate(mockReq('/a', { cookie }), returning, () => {
      admitted = true;
      returning.end('ok');
    });
    assert.equal(admitted, true, 'the ephemeral secret still signs/verifies within the process');
    assert.equal(warnings.length, 1, 'exactly one warning about the missing secret');
    assert.match(warnings[0]!, /secret/i);
    slow.end();
  } finally {
    console.warn = origWarn;
  }
});
