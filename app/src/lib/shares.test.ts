import { test } from "node:test";
import assert from "node:assert/strict";
import { quoteDeposit, quoteWithdraw, matchingY } from "./shares.ts";

test("first deposit locks 1000 shares", () => {
  assert.deepEqual(quoteDeposit(7000n, 3000n, 0n, 0n, 0n), { shares: 9000n, amountX: 7000n, amountY: 3000n });
  assert.equal(quoteDeposit(9999n, 0n, 0n, 0n, 0n), null);
});

test("later deposits are pro-rata on the scarce side and round up", () => {
  // Vault: 100 X, 50 Y, 1000 shares. Offer 10 X, 100 Y: X is scarce -> 100 shares, 10 X, 5 Y.
  assert.deepEqual(quoteDeposit(10n, 100n, 100n, 50n, 1000n), { shares: 100n, amountX: 10n, amountY: 5n });
  // 3 shares of 7 X / 1000 shares: 0.021 X rounds up to 1.
  assert.deepEqual(quoteDeposit(1n, 1n, 7n, 7n, 1000n), { shares: 142n, amountX: 1n, amountY: 1n });
  assert.equal(quoteDeposit(0n, 0n, 100n, 50n, 1000n), null);
});

test("withdrawals round down", () => {
  assert.deepEqual(quoteWithdraw(1n, 999n, 1001n, 1000n), { x: 0n, y: 1n });
});

test("matching amount keeps the vault's ratio", () => {
  assert.equal(matchingY(10n, 100n, 7000n), 700n);
});
