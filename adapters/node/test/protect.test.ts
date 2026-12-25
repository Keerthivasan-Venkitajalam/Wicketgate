import { test } from 'node:test';
import assert from 'node:assert/strict';
import { wicketgate } from '../src/index.js';
import { mockReq, MockRes } from './harness.js';

test('protect mode: stranger waits, open path and returning visitor pass, forgery rejected', () => {
  const gate = wicketgate({
    mode: 'protect',
    capacity: 1,
    secret: 'test-secret',
    patienceMs: 4000,
    openPaths: ['/robots.txt'],
    cost: () => 'expensive',
  });

  // 1) Occupy the single slot with a slow request (handler never ends).
  const slow = new MockRes();
  let slowAdmitted = false;
  gate(mockReq('/dashboard'), slow, () => {
    slowAdmitted = true;
  });
  assert.equal(slowAdmitted, true, 'the first request takes the only slot');
  assert.equal(gate.stats().inflight, 1);

  // 2) A brand-new stranger to an expensive route is sent the waiting page.
  const stranger = new MockRes();
  let strangerAdmitted = false;
  gate(mockReq('/dashboard'), stranger, () => {
    strangerAdmitted = true;
  });
  assert.equal(strangerAdmitted, false, 'the stranger is not passed to the app');
  assert.equal(stranger.statusCode, 503);
  assert.equal(stranger.getHeader('retry-after'), '4', 'Retry-After in seconds');
  assert.match(stranger.body, /http-equiv="refresh"/, 'no-JS self-refreshing page');
  assert.match(stranger.body, /One moment, please/);
  const setCookie = stranger.setCookie();
  assert.ok(setCookie, 'a signed cookie is set so the next try is favored');
  assert.match(setCookie!, /^wicket=/);
  assert.match(setCookie!, /HttpOnly/);
  assert.match(setCookie!, /SameSite=Lax/);

  // 3) An open path is never gated, even while over budget.
  const open = new MockRes();
  let openAdmitted = false;
  gate(mockReq('/robots.txt'), open, () => {
    openAdmitted = true;
    open.end('User-agent: *');
  });
  assert.equal(openAdmitted, true);
  assert.notEqual(open.statusCode, 503);

  // 4) A returning visitor replays the signed cookie and passes.
  const cookie = stranger.cookiePair()!;
  const returning = new MockRes();
  let returningAdmitted = false;
  gate(mockReq('/dashboard', { cookie }), returning, () => {
    returningAdmitted = true;
    returning.end('ok');
  });
  assert.equal(returningAdmitted, true, 'valid cookie is favored over budget');
  assert.notEqual(returning.statusCode, 503);

  // 5) A forged/altered cookie is rejected and treated as a stranger.
  const forged = tamper(cookie);
  const impostor = new MockRes();
  let impostorAdmitted = false;
  gate(mockReq('/dashboard', { cookie: forged }), impostor, () => {
    impostorAdmitted = true;
  });
  assert.equal(impostorAdmitted, false, 'a tampered signature does not get favored');
  assert.equal(impostor.statusCode, 503);

  // Release the slow slot; accounting adds up.
  slow.end('done');
  assert.equal(gate.stats().inflight, 0);

  const s = gate.stats();
  assert.equal(s.gated, 2, 'the stranger and the impostor were gated');
  assert.equal(s.byReason.open, 1);
  assert.equal(s.byReason.returning, 1);
  assert.equal(s.byReason.underBudget, 1, 'only the first slow request was under budget');
});

test('protect mode: under capacity, nobody is gated', () => {
  const gate = wicketgate({ mode: 'protect', capacity: 4, secret: 's', cost: () => 'expensive' });
  for (let i = 0; i < 4; i++) {
    const res = new MockRes();
    let admitted = false;
    gate(mockReq(`/p/${i}`), res, () => {
      admitted = true;
      res.end('ok');
    });
    assert.equal(admitted, true);
    assert.notEqual(res.statusCode, 503);
  }
  assert.equal(gate.stats().gated, 0);
});

/** Flip the last character of the cookie's signature so verification fails. */
function tamper(cookiePair: string): string {
  const last = cookiePair.slice(-1);
  const replacement = last === 'A' ? 'B' : 'A';
  return cookiePair.slice(0, -1) + replacement;
}
