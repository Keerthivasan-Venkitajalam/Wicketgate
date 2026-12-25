import { test } from 'node:test';
import assert from 'node:assert/strict';
import { wicketgate } from '../src/index.js';
import { mockReq, MockRes } from './harness.js';

test('automatic cost: a fast-measured route becomes cheap and keeps flowing under load', () => {
  const gate = wicketgate({ mode: 'protect', capacity: 1, secret: 's', expensiveMs: 50 });

  // Measure /cheap a few times while nothing else is in flight. Each handler
  // ends synchronously, so the measured latency is ~0 ms (well under 50 ms).
  for (let i = 0; i < 5; i++) {
    const res = new MockRes();
    gate(mockReq('/cheap'), res, () => res.end('ok'));
  }
  const routes = gate.stats().routes;
  assert.ok(routes['GET /cheap'], 'the route was learned');
  assert.equal(routes['GET /cheap']?.cost, 'cheap', 'fast route classified cheap');
  assert.equal(routes['GET /cheap']?.samples, 5);

  // Occupy the single slot with a different, held request.
  const slow = new MockRes();
  gate(mockReq('/heavy'), slow, () => {});
  assert.equal(gate.stats().inflight, 1);

  // A new stranger to the cheap route still passes — cheap pages flow for all.
  const cheapStranger = new MockRes();
  let cheapAdmitted = false;
  gate(mockReq('/cheap'), cheapStranger, () => {
    cheapAdmitted = true;
    cheapStranger.end('ok');
  });
  assert.equal(cheapAdmitted, true);
  assert.notEqual(cheapStranger.statusCode, 503);

  // A new stranger to an unmeasured route (unknown => expensive) is gated.
  const unknownStranger = new MockRes();
  let unknownAdmitted = false;
  gate(mockReq('/unknown'), unknownStranger, () => {
    unknownAdmitted = true;
  });
  assert.equal(unknownAdmitted, false);
  assert.equal(unknownStranger.statusCode, 503);

  slow.end();
  assert.equal(gate.stats().byReason.cheap, 1, 'the cheap stranger was admitted as cheap');
});

test('route shapes fold ids so similar pages share one cost', () => {
  const gate = wicketgate({ mode: 'observe', capacity: 8, secret: 's' });
  gate(mockReq('/user/42/commit/9f3c1a2b'), new MockRes(), (res?: unknown) => void res);
  // Drive two different concrete ids through the same shape.
  const a = new MockRes();
  gate(mockReq('/user/42/commit/9f3c1a2b4d5e'), a, () => a.end('ok'));
  const b = new MockRes();
  gate(mockReq('/user/99/commit/77ab00ff1234'), b, () => b.end('ok'));

  const routes = gate.stats().routes;
  assert.ok(routes['GET /user/#/commit/#'], 'numeric and hex ids fold to #');
  assert.equal(routes['GET /user/#/commit/#']?.samples, 2);
});
