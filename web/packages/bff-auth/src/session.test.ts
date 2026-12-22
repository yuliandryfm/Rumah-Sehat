import { describe, expect, test } from "vitest";
import { SessionManager, constantTimeEqual, isWellFormedId, newRandomId, type LoginTransaction } from "./session.ts";
import { randomKey } from "./testing/fixtures.ts";
import { TokenSealer } from "./token-crypto.ts";
import { MemoryBackend } from "./testing/memory-backend.ts";
import { sessionSuite } from "./testing/session-suite.ts";

const backends: MemoryBackend[] = [];

sessionSuite("MemoryBackend", {
  backend(clock) {
    const b = new MemoryBackend(clock.now);
    backends.push(b);
    return b;
  },
  dump(app) {
    const b = backends.at(-1);
    if (b === undefined) {
      throw new Error("backend belum dibuat");
    }
    const keys = b.keys().filter((k) => k.startsWith(`rs:bff:${app}:`));
    return Promise.resolve({ keys, text: JSON.stringify(keys.map((k) => [k, b.raw(k)])) });
  },
});

describe("ID acak dan perbandingan", () => {
  test("ID sesi 256 bit base64url, unik", () => {
    const ids = new Set(Array.from({ length: 200 }, () => newRandomId()));
    expect(ids.size).toBe(200);
    for (const id of ids) {
      expect(isWellFormedId(id)).toBe(true);
    }
  });

  test("constantTimeEqual membedakan nilai dan panjang berbeda", () => {
    expect(constantTimeEqual("abc", "abc")).toBe(true);
    expect(constantTimeEqual("abc", "abd")).toBe(false);
    expect(constantTimeEqual("abc", "abcd")).toBe(false);
  });
});

describe("bentuk transaksi login (trace: TD-247, US-103 AC6, review keamanan A32-T15 S-02 butir 2)", () => {
  const sm = (): SessionManager =>
    new SessionManager({
      appName: "ujitx",
      backend: new MemoryBackend(() => Date.now()),
      sealer: new TokenSealer({ current: { id: "k1", key: randomKey() } }),
    });
  const dasar = { state: "s", nonce: "n", code_verifier: "v", return_to: "/" };
  const SUBJEK = "f47ac10b-58cc-4372-a567-0e02b2c3d479";

  test.each([
    ["login biasa", dasar],
    ["login ulang dengan subjek", { ...dasar, max_age: 0, reauth_sub: SUBJEK }],
    ["login ulang tanpa sesi aktif", { ...dasar, max_age: 0 }],
    ["ubah password (US-103 AC6)", { ...dasar, kc_action: "UPDATE_PASSWORD", reauth_sub: SUBJEK }],
  ])("diterima: %s", async (_n, tx) => {
    const m = sm();
    expect(await m.takeLogin(await m.saveLogin(tx as LoginTransaction))).toEqual(tx);
  });

  test.each([
    ["max_age 300", { max_age: 300 }],
    ["max_age 1", { max_age: 1 }],
    ["max_age -1", { max_age: -1 }],
    ["max_age string", { max_age: "0" }],
    ["max_age null", { max_age: null }],
    ["max_age true", { max_age: true }],
    ["reauth_sub kosong", { max_age: 0, reauth_sub: "" }],
    ["reauth_sub angka", { max_age: 0, reauth_sub: 7 }],
    ["reauth_sub null", { max_age: 0, reauth_sub: null }],
    ["reauth_sub tanpa max_age", { reauth_sub: SUBJEK }],
    ["kunci tambahan", { prompt: "none" }],
    ["kc_action tanpa reauth_sub", { kc_action: "UPDATE_PASSWORD" }],
    ["kc_action reauth_sub kosong", { kc_action: "UPDATE_PASSWORD", reauth_sub: "" }],
    ["kc_action bersama max_age", { kc_action: "UPDATE_PASSWORD", reauth_sub: SUBJEK, max_age: 0 }],
    ["kc_action lain", { kc_action: "delete_account", reauth_sub: SUBJEK }],
    ["kc_action huruf kecil", { kc_action: "update_password", reauth_sub: SUBJEK }],
    ["kc_action null", { kc_action: null, reauth_sub: SUBJEK }],
  ])("NEGATIF ditolak (gagal-tertutup): %s", async (_n, ubah) => {
    const m = sm();
    expect(await m.takeLogin(await m.saveLogin({ ...dasar, ...ubah } as unknown as LoginTransaction))).toBeNull();
  });
});
