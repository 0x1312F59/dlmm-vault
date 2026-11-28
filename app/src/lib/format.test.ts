import { test } from "node:test";
import assert from "node:assert/strict";
import { fmt, parseAmount } from "./format.ts";

test("fmt trims and groups", () => {
  assert.equal(fmt(1_234_567_890_000n, 9), "1,234.5678");
  assert.equal(fmt(5n, 9), "<0.0001");
  assert.equal(fmt(0n, 6), "0");
});

test("parseAmount is exact and rejects extra precision", () => {
  assert.equal(parseAmount("1.5", 9), 1_500_000_000n);
  assert.equal(parseAmount("0.000001", 6), 1n);
  assert.equal(parseAmount("0.0000001", 6), null);
  assert.equal(parseAmount("abc", 6), null);
  assert.equal(parseAmount("", 6), 0n);
});
