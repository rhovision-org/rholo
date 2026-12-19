// Foreign-peer acceptance scenarios for rholo issue #734.
//
// The peer is Agoric's published `@endo/ocapn` 1.1.1 over its WebSocket netlayer. This is a shape
// and boundary acceptance harness, not a claim that `@agoric/ertp` runs unchanged: the node is the
// RChain ERTP contract, and the peer observes its documented replies and refusals.
//
// One process per scenario; the shell driver starts a fresh node for each scenario so tokens,
// revocations and chain state never leak between observations.

import '@endo/init';

import assert from 'node:assert/strict';
import { createPrivateKey, createPublicKey } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import { inspect } from 'node:util';

import { makeClient } from '@endo/ocapn';
import { makeWebSocketNetLayer } from '@endo/ocapn/netlayer/ws';
import { makeTagged } from '@endo/pass-style';
import { E } from '@endo/eventual-send';

const SWISS_ERTP = 'rho:rchain:ertp';
const SWISS_ECHO = 'IO58l1laTyhcrgDKbEzFOO32MDd6zE5w';
const BASE32_ALPHABET = 'abcdefghijklmnopqrstuvwxyz234567';

const base32Encode = bytes => {
  let value = 0;
  let bits = 0;
  let output = '';
  for (const byte of bytes) {
    value = value * 256 + byte;
    bits += 8;
    while (bits >= 5) {
      const divisor = 2 ** (bits - 5);
      const index = Math.floor(value / divisor);
      output += BASE32_ALPHABET[index];
      value -= index * divisor;
      bits -= 5;
    }
  }
  if (bits > 0) {
    output += BASE32_ALPHABET[value * 2 ** (5 - bits)];
  }
  return output;
};

const verifyingKeyOf = identityFile => {
  const stored = readFileSync(identityFile);
  if (stored.length !== 64) {
    throw new Error(`expected a 64-byte identity, got ${stored.length}`);
  }
  const pkcs8 = Buffer.concat([
    Buffer.from('302e020100300506032b657004220420', 'hex'),
    stored.subarray(0, 32),
  ]);
  const spki = createPublicKey(
    createPrivateKey({ key: pkcs8, format: 'der', type: 'pkcs8' }),
  ).export({ type: 'spki', format: 'der' });
  return Buffer.from(spki.subarray(spki.length - 32));
};

const quietLogger = {
  log: () => {},
  info: () => {},
  error: (...args) => console.error('peer_error:', ...args),
};

const makePeer = async ({ identityFile, port, wrongKey = false, label = 'd5' }) => {
  const key = verifyingKeyOf(identityFile);
  if (wrongKey) {
    key[0] ^= 0x01;
  }
  const client = makeClient({ debugLabel: label, verbose: false, logger: quietLogger });
  await client.registerNetlayer((handlers, logger) =>
    makeWebSocketNetLayer({ handlers, logger, specifiedPort: 0 }),
  );
  const designator = base32Encode(key);
  const location = {
    type: 'ocapn-peer',
    designator,
    transport: 'websocket',
    hints: { url: `ws://127.0.0.1:${port}` },
  };
  return { client, location, designator };
};

const fetchObj = async (peer, swiss) =>
  peer.client.enlivenSturdyRef(peer.client.makeSturdyRef(peer.location, swiss));

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

const withTimeout = async (promise, ms, what) => {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${what} timed out after ${ms}ms`)), ms);
  });
  try {
    return await Promise.race([promise, timeout]);
  } finally {
    clearTimeout(timer);
  }
};

const settle = async promise => {
  try {
    const value = await promise;
    return { ok: true, value, at: process.hrtime.bigint() };
  } catch (reason) {
    return { ok: false, reason, at: process.hrtime.bigint() };
  }
};

const reasonText = reason => {
  if (typeof reason === 'string') return reason;
  if (reason instanceof Error) return reason.message;
  return inspect(reason);
};

const fields = (value, what) => {
  if (value && value[Symbol.toStringTag] === 'rho:tuple' && Array.isArray(value.payload)) {
    return value.payload;
  }
  if (Array.isArray(value)) {
    return value;
  }
  throw new Error(`${what}: expected a tuple, got ${inspect(value)}`);
};

const isTruthyTuple = (reply, what) => {
  const [status, value] = fields(reply, what);
  assert.equal(status, true, `${what}: expected (true, value), got ${inspect(reply)}`);
  return value;
};

const getJson = async url => {
  const response = await fetch(url);
  assert.ok(response.ok, `GET ${url} -> ${response.status}`);
  return response.json();
};

const postJson = async (url, body) => {
  const response = await fetch(url, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (!response.ok) {
    throw new Error(`POST ${url} -> ${response.status}: ${await response.text()}`);
  }
  return response.json();
};

const height = async httpBase => {
  const status = await getJson(`${httpBase}/api/status`);
  assert.equal(typeof status.latestBlockNumber, 'number', `status: ${inspect(status)}`);
  return status.latestBlockNumber;
};

const waitForFile = async (path, ms, what) => {
  const deadline = Date.now() + ms;
  while (!existsSync(path)) {
    if (Date.now() >= deadline) throw new Error(`${what}: signal file did not appear`);
    await sleep(50);
  }
};

const assertEchoReply = (reply, label) => {
  assert.ok(Array.isArray(reply), `echo reply is not a list: ${inspect(reply)}`);
  assert.equal(String(reply[0]), 'Symbol(echo)', `echo selector: ${inspect(reply)}`);
  assert.equal(reply[1], label, `echo payload: ${inspect(reply)}`);
};

const echoCall = async (peer, label) => {
  const echo = await fetchObj(peer, SWISS_ECHO);
  const reply = await withTimeout(E(echo).echo(label), 15_000, 'echo');
  assertEchoReply(reply, label);
  return echo;
};

const scenarioIdentity = async ([identityFile, port]) => {
  const peer = await makePeer({ identityFile, port, label: 'identity' });
  const echo = await echoCall(peer, 'identity-ok');
  assert.ok(echo);
  console.log('ok: websocket designator is base32(Ed25519 verifying key)');
  console.log('ok: @endo/ocapn verified the node challenge signature against the dialled key');

  const wrong = await makePeer({
    identityFile,
    port,
    wrongKey: true,
    label: 'identity-wrong',
  });
  let refused;
  try {
    const obj = await withTimeout(
      fetchObj(wrong, SWISS_ECHO),
      15_000,
      'wrong-key enlivenSturdyRef',
    );
    refused = { ok: true, value: obj };
  } catch (reason) {
    refused = { ok: false, reason };
  }
  if (refused.ok) {
    throw new Error('a wrong-key designator unexpectedly established a usable session');
  }
  if (String(reasonText(refused.reason)).includes('timed out after')) {
    throw new Error('a wrong-key dial hung instead of refusing');
  }
  console.log(`ok: wrong-key client refused (${reasonText(refused.reason)})`);
  console.log('note: this is client verification of the server; websocket does not authenticate the client');
};

const scenarioErtp = async ([identityFile, port]) => {
  const peer = await makePeer({ identityFile, port, label: 'ertp' });
  const ertp = await fetchObj(peer, SWISS_ERTP);

  const kit = await withTimeout(E(ertp).makeIssuerKit('D5', 'nat'), 30_000, 'makeIssuerKit');
  assert.ok(Array.isArray(kit) && kit.length === 3, `kit: ${inspect(kit)}`);
  const [brand, mint, issuer] = kit;

  const nameReply = await withTimeout(E(issuer).getAllegedName(), 30_000, 'getAllegedName');
  assert.equal(isTruthyTuple(nameReply, 'getAllegedName'), 'D5');
  await sleep(1_200);

  const kindReply = await withTimeout(E(issuer).getAssetKind(), 30_000, 'getAssetKind');
  assert.equal(isTruthyTuple(kindReply, 'getAssetKind'), 'nat');
  await sleep(1_200);

  const amountMath = await withTimeout(E(issuer).getAmountMath(), 30_000, 'getAmountMath');
  await sleep(1_200);

  const purse = await withTimeout(E(issuer).makeEmptyPurse(), 30_000, 'makeEmptyPurse');
  await sleep(1_200);

  const mintIssuer = await withTimeout(E(mint).getIssuer(), 30_000, 'mint.getIssuer');
  assert.ok(mintIssuer, 'mint.getIssuer returned no capability');

  const balance = await withTimeout(E(purse).getCurrentAmount(), 30_000, 'getCurrentAmount');
  const balanceAmount = isTruthyTuple(balance, 'getCurrentAmount');
  const [balanceBrand, balanceValue] = fields(balanceAmount, 'balance amount');
  assert.ok(balanceBrand, 'balance must carry the brand capability');
  assert.equal(balanceValue, 0n, 'a fresh purse is empty');

  const made = await withTimeout(E(amountMath).make(brand, 10n), 30_000, 'amountMath.make');
  assert.ok(made, 'amountMath.make returned no capability');
  await sleep(1_200);

  const amountArg = makeTagged('rho:tuple', [brand, 10n]);
  const valueReply = await withTimeout(
    E(amountMath).getValue(amountArg),
    30_000,
    'amountMath.getValue',
  );
  const [valueOk, value] = fields(valueReply, 'amountMath.getValue');
  assert.equal(valueOk, true, `getValue: ${inspect(valueReply)}`);
  assert.equal(value, 10n, `getValue value: ${inspect(value)}`);

  await sleep(1_200);
  const unsupported = await withTimeout(
    E(issuer).getCurrentAmountNotifier(),
    30_000,
    'getCurrentAmountNotifier',
  );
  const [unsupportedOk, unsupportedReason] = fields(
    unsupported,
    'getCurrentAmountNotifier',
  );
  assert.equal(unsupportedOk, false, 'unsupported arm must be an ordinary (false, reason) value');
  assert.match(String(unsupportedReason), /not supported/i);

  console.log('ok: fetched rho:rchain:ertp and imported brand, mint and issuer capabilities');
  console.log('ok: issuer getAllegedName/getAssetKind and mint getIssuer answered');
  console.log('ok: returned capacity objects crossed as descriptors');
  console.log('ok: getCurrentAmount is (true, (brand, 0))');
  console.log('ok: imported brand passed back to amountMath.make; getValue returned (true, 10)');
  console.log('ok: an unsupported ERTP arm is a (false, reason) value, not a CapTP break');
};

const scenarioAttenuation = async ([identityFile, port, httpBase]) => {
  const peer = await makePeer({ identityFile, port, label: 'attenuation' });
  const ertp = await fetchObj(peer, SWISS_ERTP);
  const before = await height(httpBase);

  const denied = await settle(withTimeout(E(ertp).transfer('x'), 10_000, 'denied transfer'));
  assert.equal(denied.ok, false, 'a denied method must not succeed');
  const reason = reasonText(denied.reason);
  if (String(reason).includes('timed out after')) {
    throw new Error('a denied method timed out instead of breaking');
  }
  assert.ok(
    reason.includes('rho:rchain:ertp') && reason.includes('makeIssuerKit'),
    `denial should name the allowed surface: ${reason}`,
  );
  assert.ok(
    !/at most|revoked/i.test(reason),
    `denial should not read as a budget or revocation refusal: ${reason}`,
  );

  await sleep(600);
  assert.equal(await height(httpBase), before, 'a denied method must not submit a deploy');

  const echo = await fetchObj(peer, SWISS_ECHO);
  const reply = await withTimeout(E(echo).echo('after-denial'), 15_000, 'echo after denial');
  assertEchoReply(reply, 'after-denial');

  console.log(`ok: denied ERTP arm broke with: ${reason}`);
  console.log('ok: chain height unchanged after the denial');
  console.log('ok: same session still answers a non-bridge fixture call');
};

const scenarioRevocation = async ([identityFile, port, httpBase, adminBase]) => {
  const peer = await makePeer({ identityFile, port, label: 'revocation' });
  const ertp = await fetchObj(peer, SWISS_ERTP);

  const kit = await withTimeout(E(ertp).makeIssuerKit('REVOKE', 'nat'), 30_000, 'makeIssuerKit');
  const issuer = kit[2];
  await sleep(1_200);
  const purse = await withTimeout(E(issuer).makeEmptyPurse(), 30_000, 'makeEmptyPurse');
  await sleep(1_200);
  const balance = await withTimeout(E(purse).getCurrentAmount(), 30_000, 'balance');
  const amount = isTruthyTuple(balance, 'balance');
  assert.equal(fields(amount, 'balance amount')[1], 0n);

  const blocksBefore = await getJson(`${httpBase}/api/blocks`);
  assert.ok(Array.isArray(blocksBefore) && blocksBefore.length > 0, 'no blocks before revoke');
  const observedBlock = blocksBefore.find(block => block.blockNumber > 0) ?? blocksBefore[0];
  assert.equal(typeof observedBlock.blockHash, 'string');
  const observedHash = observedBlock.blockHash;
  const beforeRevoke = await height(httpBase);

  const single = await postJson(`${adminBase}/api/v1/ocapn/revoke`, {
    capability: 'rho:rchain:ertp',
  });
  assert.equal(single.already, false, `revoke response: ${inspect(single)}`);
  const listed = await getJson(`${adminBase}/api/v1/ocapn/revocations`);
  assert.equal(listed.all, false);
  assert.ok(listed.capabilities.includes('rho:rchain:ertp'), `listing: ${inspect(listed)}`);

  const refusedErtp = await settle(
    withTimeout(E(ertp).makeIssuerKit('AFTER', 'nat'), 10_000, 'revoked ertp'),
  );
  assert.equal(refusedErtp.ok, false, 'a revoked facet must refuse new calls');
  const ertpReason = reasonText(refusedErtp.reason);
  assert.ok(/revoked/i.test(ertpReason) && ertpReason.includes('rho:rchain:ertp'), ertpReason);
  await sleep(600);
  assert.equal(await height(httpBase), beforeRevoke, 'a revoked facet must not submit a deploy');

  const echo = await fetchObj(peer, SWISS_ECHO);
  const sessionReply = await withTimeout(E(echo).echo('after-facet-revoke'), 15_000, 'echo');
  assertEchoReply(sessionReply, 'after-facet-revoke');

  await sleep(1_200);
  const heldBalance = await withTimeout(E(purse).getCurrentAmount(), 30_000, 'held balance');
  assert.equal(fields(heldBalance, 'held balance')[0], true, 'held purse must stay readable');

  const all = await postJson(`${adminBase}/api/v1/ocapn/revoke`, { all: true });
  assert.equal(all.all, true, `revoke all response: ${inspect(all)}`);
  const listedAll = await getJson(`${adminBase}/api/v1/ocapn/revocations`);
  assert.equal(listedAll.all, true);

  const refusedPurse = await settle(
    withTimeout(E(purse).getCurrentAmount(), 10_000, 'revoked purse'),
  );
  assert.equal(refusedPurse.ok, false, 'revoke-all must refuse the held purse too');
  assert.match(reasonText(refusedPurse.reason), /revoked/i);

  const sessionAfterAll = await withTimeout(
    E(echo).echo('after-all-revoke'),
    15_000,
    'echo after all',
  );
  assertEchoReply(sessionAfterAll, 'after-all-revoke');

  const blockAfter = await getJson(`${httpBase}/api/block/${observedHash}`);
  assert.ok(
    JSON.stringify(blockAfter).includes(observedHash),
    `observed block ${observedHash} must remain readable through HTTP: ${inspect(blockAfter)}`,
  );

  console.log('ok: single-facet revocation recorded and listed');
  console.log('ok: revoked ERTP refuses a new call without moving the chain');
  console.log('ok: returned purse stays readable after revoking the published name');
  console.log('ok: revoke-all refuses the held purse too');
  console.log('ok: session survives refusals; fixture calls still answer');
  console.log('ok: a previously observed block remains readable through HTTP');
};

const scenarioBoundsCapability = async ([identityFile, port, httpBase]) => {
  const peerA = await makePeer({ identityFile, port, label: 'bounds-a' });
  const peerB = await makePeer({ identityFile, port, label: 'bounds-b' });
  const ertpA = await fetchObj(peerA, SWISS_ERTP);
  const ertpB = await fetchObj(peerB, SWISS_ERTP);
  const before = await height(httpBase);

  const [a, b] = await Promise.all([
    settle(withTimeout(E(ertpA).makeIssuerKit('A', 'nat'), 30_000, 'session A')),
    settle(withTimeout(E(ertpB).makeIssuerKit('B', 'nat'), 30_000, 'session B')),
  ]);
  const fulfilled = [a, b].filter(r => r.ok);
  const refused = [a, b].filter(r => !r.ok);
  assert.equal(fulfilled.length, 1, `expected one admitted call: ${inspect([a, b])}`);
  assert.equal(refused.length, 1, `expected one refused call: ${inspect([a, b])}`);
  const reason = reasonText(refused[0].reason);
  assert.ok(
    reason.includes('one capability may take at most 1'),
    `expected the per-capability refusal, got: ${reason}`,
  );
  assert.ok(
    refused[0].at <= fulfilled[0].at,
    'the capability-share refusal should settle before the admitted call completes',
  );
  assert.ok((await height(httpBase)) > before, 'the one admitted call should produce a block');

  console.log(`ok: two sessions contending for one capability refuse one: ${reason}`);
  console.log('ok: the refusal settled before the admitted deployment completed');
  console.log('ok: node-wide and registration caps are not claimed by this scenario');
};

const scenarioBoundsSession = async ([identityFile, port, httpBase]) => {
  const peer = await makePeer({ identityFile, port, label: 'bounds-session' });
  const ertp = await fetchObj(peer, SWISS_ERTP);
  const kit = await withTimeout(E(ertp).makeIssuerKit('S', 'nat'), 30_000, 'setup kit');
  const [, mint, issuer] = kit;
  await sleep(1_200);
  const purse = await withTimeout(E(issuer).makeEmptyPurse(), 30_000, 'setup purse');
  assert.ok(mint && issuer && purse);
  await sleep(1_200);

  const before = await height(httpBase);
  // The bridge consumes a session token before rendering arguments. A Float64 is not a Rholang
  // value, so the first two calls take the two-token session burst and break before any deploy;
  // the third must hit the session share. This observes the session bound through the real peer
  // even though the node's single session loop awaits a deploy reply inline.
  const [one, two, three] = await Promise.all([
    settle(withTimeout(E(issuer).getAllegedName(1.5), 30_000, 'call 1')),
    settle(withTimeout(E(mint).getIssuer(1.5), 30_000, 'call 2')),
    settle(withTimeout(E(purse).getCurrentAmount(1.5), 30_000, 'call 3')),
  ]);
  const all = [one, two, three];
  assert.equal(all.filter(r => r.ok).length, 0, `no call should succeed: ${inspect(all)}`);
  const sessionRefusals = all.filter(r =>
    reasonText(r.reason).includes('this session may take at most 2'),
  );
  assert.equal(
    sessionRefusals.length,
    1,
    `expected one per-session refusal: ${inspect(all.map(r => reasonText(r.reason)))}`,
  );
  const argumentRefusals = all.filter(r => reasonText(r.reason).includes('Float64'));
  assert.equal(
    argumentRefusals.length,
    2,
    `expected two calls to break on the non-Rholang argument: ${inspect(all.map(r => reasonText(r.reason)))}`,
  );
  assert.equal(
    await height(httpBase),
    before,
    'these three calls must not submit deploys',
  );

  console.log(`ok: one session issuing three distinct capability calls hits the session share: ${reasonText(sessionRefusals[0].reason)}`);
  console.log('ok: the two calls inside the burst broke on the non-Rholang Float64 argument before a deploy');
  console.log('note: the node processes one bridge deploy at a time per session, so the burst is observed via the post-budget argument refusal; the numeric 2/s cap is also covered by the Rust budget unit tests');
};

const scenarioEchoSession = async ([identityFile, port, label]) => {
  const peer = await makePeer({ identityFile, port, label: `echo-${label}` });
  await echoCall(peer, label);
  console.log(`ok: fresh session answered echo(${JSON.stringify(label)})`);
};

const scenarioHold = async ([identityFile, port, label]) => {
  const peer = await makePeer({ identityFile, port, label: `hold-${label}` });
  await echoCall(peer, `${label}-ready`);
  console.log(`READY ${label}`);
  setInterval(() => {}, 1_000);
};

const scenarioHoldEcho = async ([identityFile, port, signalFile, label]) => {
  const peer = await makePeer({ identityFile, port, label: `hold-echo-${label}` });
  const echo = await echoCall(peer, `${label}-before`);
  console.log(`READY ${label}`);
  await waitForFile(signalFile, 30_000, `${label} signal`);
  const reply = await withTimeout(E(echo).echo(`${label}-after`), 15_000, 'post-kill echo');
  assertEchoReply(reply, `${label}-after`);
  console.log(`ok: surviving session answered echo(${JSON.stringify(`${label}-after`)})`);
  process.exit(0);
};

const main = async () => {
  const [scenario, ...args] = process.argv.slice(2);
  const scenarios = {
    identity: scenarioIdentity,
    ertp: scenarioErtp,
    attenuation: scenarioAttenuation,
    revocation: scenarioRevocation,
    'bounds-capability': scenarioBoundsCapability,
    'bounds-session': scenarioBoundsSession,
    'echo-session': scenarioEchoSession,
    hold: scenarioHold,
    'hold-echo': scenarioHoldEcho,
  };
  const run = scenarios[scenario];
  if (!run) {
    throw new Error(`unknown scenario ${JSON.stringify(scenario)}`);
  }
  await run(args);
  process.exit(0);
};

main().catch(error => {
  const detail =
    error && typeof error === 'object' && 'stack' in error && error.stack
      ? error.stack
      : inspect(error, { depth: 6 });
  console.error(`FAIL: ${detail}`);
  console.error(`kind: ${typeof error} ${Object.prototype.toString.call(error)}`);
  if (error && typeof error === 'object') {
    console.error(`message: ${inspect(error.message)}`);
    console.error(`cause: ${inspect(error.cause)}`);
  }
  process.exit(1);
});
