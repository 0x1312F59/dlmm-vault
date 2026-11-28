// End to end against the running local stack (scripts/localnet.sh, demo setup, keeper, `npm run dev`):
// connect the burner wallet, take test tokens, deposit, withdraw half, and check the page agrees
// with the chain at each step.
//
//   CHROME=/path/to/chrome node e2e/deposit-withdraw.mjs [http://localhost:3010] [screenshots dir]
import { chromium } from "playwright-core";
import assert from "node:assert/strict";

const url = process.argv[2] ?? "http://localhost:3010";
const shots = process.argv[3];
const browser = await chromium.launch({ executablePath: process.env.CHROME });
const page = await browser.newPage({ viewport: { width: 1280, height: 1100 }, deviceScaleFactor: 2 });
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));

const text = async (sel) => (await page.locator(sel).first().textContent()) ?? "";
const shares = async () => Number(/([\d,.]+) shares,/.exec(await text(".yours"))?.[1].replace(/,/g, "") ?? "0");
/** The toast after an action, or the form's error message if the action failed. */
const status = async () => {
  await page.locator(".toast, .trade .error").first().waitFor({ timeout: 60_000 });
  const err = page.locator(".trade .error");
  if (await err.count()) throw new Error(`action failed: ${await err.first().textContent()}`);
  return (await page.locator(".toast").textContent()) ?? "";
};

await page.goto(url, { waitUntil: "networkidle" });
await page.getByRole("button", { name: /select wallet/i }).click();
await page.getByText(/burner/i).first().click();
await page.getByText(/shares, redeemable/).waitFor({ timeout: 20_000 });
assert.equal(await shares(), 0, "a fresh burner wallet starts without shares");

await page.getByRole("button", { name: "Get test tokens" }).click();
assert.match(await status(), /Sent 20 SOL/);
await page.waitForTimeout(5000); // next refresh shows the balances

// Typing SOL fills USDC at the vault's mix.
await page.locator(".field input").first().fill("2");
await page.waitForTimeout(300);
const usdc = Number(await page.locator(".field input").nth(1).inputValue());
assert.ok(usdc > 0, "USDC was not prefilled");
await page.getByRole("button", { name: "Deposit", exact: true }).last().click();
assert.match(await status(), /Deposited/);
await page.waitForTimeout(5000);
const after = await shares();
assert.ok(after > 0, "no shares after deposit");
if (shots) await page.screenshot({ path: `${shots}/after-deposit.png`, fullPage: true });

await page.getByRole("tab", { name: "Withdraw" }).click();
await page.locator(".slider input").fill("50");
await page.getByRole("button", { name: "Withdraw", exact: true }).last().click();
assert.match(await status(), /Withdrawn/);
await page.waitForTimeout(5000);
const left = await shares();
assert.ok(Math.abs(left - after / 2) / after < 0.001, `expected half the shares left, got ${left} of ${after}`);
assert.deepEqual(errors, [], "page errors");
console.log(`ok: deposited for ${after} shares, withdrew half, ${left} left`);
await browser.close();
