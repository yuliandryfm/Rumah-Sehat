// US-103 AC6 realm `admin` (F1-T79, CR-017): ubah password lewat required action Keycloak `UPDATE_PASSWORD` atas
// permintaan aplikasi (`GET /auth/login?action=update-password`, KEPUTUSAN-630). Autentikasi ulang dipaksa Keycloak
// (`maxAuthAge(0)`, diuji keycloak-check `cek_ubah_password_saat_login`); di sini diuji sisi BFF: opsi opt-in, subjek
// hanya dari sesi server, subjek lain ditolak, transaksi tersegel gagal-tertutup, dan hasil `kc_action_status` hanya
// menjadi penanda pesan di layar. trace: US-103 AC6

import { afterAll, beforeAll, beforeEach, describe, expect, test } from "vitest";
import { loadBffConfig } from "./config.ts";
import { createBffCore, type BffCore } from "./core.ts";
import { createBffRoutes, type BffLogger, type BffRoutes } from "./routes.ts";
import { BffBrowser, FakeApi, ORIGIN, expectNoSecrets, type Sent } from "./testing/bff-harness.ts";
import { FakeOp } from "./testing/fake-op.ts";
import { TestClock, testEnv, testSecrets } from "./testing/fixtures.ts";
import { MemoryBackend } from "./testing/memory-backend.ts";

const secrets = testSecrets();
const op = new FakeOp({
  clientId: "rs-backoffice-bff",
  clientSecret: secrets.oidcClientSecret.expose(),
  redirectUri: `${ORIGIN}/auth/callback`,
});
const api = new FakeApi();
const SID = "__Host-rs_backoffice_sid";
const LOGIN = "__Host-rs_backoffice_login";
const SUB_A = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
const SUB_B = "0193a1b2-0000-7000-8000-00000000000b";
const detik = (): number => Math.floor(Date.now() / 1000);

let clock: TestClock;
let backend: MemoryBackend;
let core: BffCore;
/** Rute dengan opsi backoffice (`allowPasswordChange`). */
let routes: BffRoutes;
/** Rute tanpa opsi (aplikasi lain, misalnya korporat). */
let routesPolos: BffRoutes;
let browser: BffBrowser;
const events: { kind: string; event: string; fields: Readonly<Record<string, string>> }[] = [];
const logger: BffLogger = {
  security: (event, fields) => events.push({ kind: "security", event, fields }),
  error: (event, fields) => events.push({ kind: "error", event, fields }),
};

beforeAll(async () => {
  await op.start();
  await api.start();
});

afterAll(async () => {
  await op.stop();
  await api.stop();
});

beforeEach(async () => {
  clock = new TestClock(Date.now());
  backend = new MemoryBackend(clock.now);
  core = await createBffCore(
    loadBffConfig(testEnv({ BFF_OIDC_ISSUER: op.issuer, BFF_OIDC_CLIENT_ID: "rs-backoffice-bff", BFF_API_BASE_URL: `${api.url}/` })),
    { secrets, backend, now: clock.now },
  );
  const dasar = { allowedApiPrefixes: ["backoffice/v1/"], upstreamTimeoutMs: 1_000, maxBodyBytes: 1024, logger } as const;
  routes = createBffRoutes(() => Promise.resolve(core), { ...dasar, allowPasswordChange: true });
  routesPolos = createBffRoutes(() => Promise.resolve(core), dasar);
  browser = new BffBrowser();
  events.length = 0;
  op.failLogoutWith = null;
});

async function mulai(query: string, r: BffRoutes = routes): Promise<URL> {
  const res = await browser.send(r.login.GET, `/auth/login${query}`);
  expect(res.res.status).toBe(303);
  return new URL(res.res.headers.get("location") ?? "");
}

async function login(sub = SUB_A): Promise<void> {
  const url = await mulai("?return_to=%2F");
  await browser.send(routes.callback.GET, `/auth/callback${op.authorize(url, sub)}`);
  expect(browser.cookies.has(SID)).toBe(true);
}

/** Ubah password sampai callback; `tambahan` = query yang ditambahkan Keycloak ke redirect (mis. kc_action_status). */
async function ubahPassword(sub: string, tambahan: string, authTime?: number | null): Promise<Sent> {
  const url = await mulai("?action=update-password&return_to=%2Fkeamanan-akun");
  const opsi = authTime === undefined ? {} : { authTime };
  return browser.send(routes.callback.GET, `/auth/callback${op.authorize(url, sub, opsi)}${tambahan}`);
}

const kunciSesi = (): string[] => backend.keys().filter((k) => k.includes(":s:"));

describe("ubah password lewat kc_action UPDATE_PASSWORD (trace: US-103 AC6, KEPUTUSAN-630, ADR-011 butir 9)", () => {
  test("sesi aktif → URL otorisasi memuat kc_action=UPDATE_PASSWORD tanpa max_age; transaksi berisi kc_action dan reauth_sub dari sesi server", async () => {
    await login();
    const url = await mulai("?action=update-password&return_to=%2Fkeamanan-akun");
    expect(url.searchParams.get("kc_action")).toBe("UPDATE_PASSWORD");
    expect(url.searchParams.has("max_age")).toBe(false);
    expect(url.searchParams.has("prompt")).toBe(false);
    const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
    expect(tx).toMatchObject({ kc_action: "UPDATE_PASSWORD", reauth_sub: SUB_A, return_to: "/keamanan-akun" });
    expect(tx).not.toHaveProperty("max_age");
    expect(events.some((e) => e.event === "bff_account_action_started" && e.fields["action"] === "update_password")).toBe(true);
  });

  test("berhasil: subjek sama → sesi baru ber-ID baru, sesi lama dihapus, kembali ke return_to dengan account_action=success; token tidak bocor", async () => {
    await login();
    const lama = browser.cookies.get(SID) ?? "";
    const r = await ubahPassword(SUB_A, "&kc_action_status=success&kc_action=UPDATE_PASSWORD");
    expect(r.res.status).toBe(303);
    expect(r.res.headers.get("location")).toBe("/keamanan-akun?account_action=success");
    const baru = browser.cookies.get(SID) ?? "";
    expect(baru).not.toBe("");
    expect(baru).not.toBe(lama);
    expect((await core.sessions.load(lama)).status).toBe("absent");
    expect((await core.sessions.load(baru)).status).toBe("active");
    expect(kunciSesi()).toHaveLength(1);
    const e = events.find((x) => x.event === "bff_account_action_returned");
    expect(e?.fields).toMatchObject({ action: "update_password", status: "success" });
    expectNoSecrets(browser.responses, op.issuedSecrets);
  });

  test("auth_time tua tidak menolak ubah password (pengguna mengetik password baru setelah autentikasi; max_age tidak dipakai)", async () => {
    await login();
    const r = await ubahPassword(SUB_A, "&kc_action_status=success", detik() - 600);
    expect(r.res.headers.get("location")).toBe("/keamanan-akun?account_action=success");
  });

  test.each([
    ["dibatalkan", "&kc_action_status=cancelled", "cancelled"],
    ["galat", "&kc_action_status=error", "error"],
    ["tanpa status", "", "error"],
    ["status tak dikenal", "&kc_action_status=SUCCESS", "error"],
    ["status berulang", "&kc_action_status=success&kc_action_status=success", "error"],
    ["status disisipi", "&kc_action_status=success%26x%3D1", "error"],
  ])("hasil %s → account_action=%s hanya dari daftar izin", async (_, tambahan, harap) => {
    await login();
    const r = await ubahPassword(SUB_A, tambahan);
    expect(r.res.headers.get("location")).toBe(`/keamanan-akun?account_action=${harap}`);
    expect(browser.cookies.has(SID)).toBe(true);
  });

  test("return_to yang sudah memuat query → account_action ditambahkan dengan &", async () => {
    await login();
    const url = await mulai("?action=update-password&return_to=%2Fkeamanan-akun%3Fdari%3Dberanda");
    const r = await browser.send(routes.callback.GET, `/auth/callback${op.authorize(url, SUB_A)}&kc_action_status=success`);
    expect(r.res.headers.get("location")).toBe("/keamanan-akun?dari=beranda&account_action=success");
  });

  test("login biasa tidak pernah membawa account_action walau Keycloak mengirim kc_action_status", async () => {
    const url = await mulai("?return_to=%2Fkeamanan-akun");
    const r = await browser.send(routes.callback.GET, `/auth/callback${op.authorize(url, SUB_A)}&kc_action_status=success`);
    expect(r.res.headers.get("location")).toBe("/keamanan-akun");
  });

  test("NEGATIF subjek lain di callback → sesi lama diakhiri, tanpa sesi baru, token baru di-logout, log tanpa subjek", async () => {
    op.revokeAllSessions();
    await login(SUB_A);
    const lama = browser.cookies.get(SID) ?? "";
    const logoutSebelum = op.calls.logout;
    const r = await ubahPassword(SUB_B, "&kc_action_status=success");
    expect(r.res.headers.get("location")).toBe("/?auth_error=failed");
    expect(browser.cookies.has(SID)).toBe(false);
    expect((await core.sessions.load(lama)).status).toBe("absent");
    expect(kunciSesi()).toEqual([]);
    expect(op.calls.logout).toBe(logoutSebelum + 1);
    expect(events.some((x) => x.event === "bff_reauth_subject_mismatch")).toBe(true);
    expect(events.some((x) => x.event === "bff_account_action_returned")).toBe(false);
    expect(JSON.stringify(events)).not.toContain(SUB_B);
    expect(JSON.stringify(events)).not.toContain(lama);
  });

  test("NEGATIF tanpa sesi aktif → parameter diabaikan, login biasa tanpa kc_action dan tanpa reauth_sub", async () => {
    const url = await mulai("?action=update-password&return_to=%2Fkeamanan-akun");
    expect(url.searchParams.has("kc_action")).toBe(false);
    const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
    expect(Object.keys(tx ?? {}).sort()).toEqual(["code_verifier", "nonce", "return_to", "state"]);
    expect(events.some((e) => e.event === "bff_account_action_without_session")).toBe(true);
  });

  test("NEGATIF sesi kedaluwarsa (tidak aktif 30 menit) → login biasa tanpa kc_action", async () => {
    await login();
    clock.advance(30 * 60_000);
    const url = await mulai("?action=update-password");
    expect(url.searchParams.has("kc_action")).toBe(false);
    const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
    expect(tx).not.toHaveProperty("kc_action");
    expect(tx).not.toHaveProperty("reauth_sub");
  });

  test("NEGATIF aplikasi tanpa opsi allowPasswordChange → parameter diabaikan walau sesi aktif", async () => {
    await login();
    const url = await mulai("?action=update-password", routesPolos);
    expect(url.searchParams.has("kc_action")).toBe(false);
    const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
    expect(Object.keys(tx ?? {}).sort()).toEqual(["code_verifier", "nonce", "return_to", "state"]);
  });

  test.each([
    ["?action=UPDATE_PASSWORD"],
    ["?action=delete_account"],
    ["?action=delete_credential"],
    ["?action=update-password&action=update-password"],
    ["?action="],
    ["?kc_action=UPDATE_PASSWORD"],
    ["?ACTION=update-password"],
  ])("NEGATIF nilai aksi selain persis satu `update-password` (%s) → diabaikan, URL tanpa kc_action", async (q) => {
    await login();
    const url = await mulai(q);
    expect(url.searchParams.has("kc_action")).toBe(false);
    const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
    expect(tx).not.toHaveProperty("kc_action");
  });

  test("NEGATIF subjek tidak pernah dari query: reauth_sub/sub di URL diabaikan", async () => {
    await login();
    await mulai(`?action=update-password&reauth_sub=${SUB_B}&sub=${SUB_B}`);
    const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
    expect(tx).toMatchObject({ kc_action: "UPDATE_PASSWORD", reauth_sub: SUB_A });
  });

  test("action bersama reauth=1 → aksi akun menang, tanpa max_age", async () => {
    await login();
    const url = await mulai("?action=update-password&reauth=1");
    expect(url.searchParams.get("kc_action")).toBe("UPDATE_PASSWORD");
    expect(url.searchParams.has("max_age")).toBe(false);
  });

  test("NEGATIF return_to=//evil → defaultReturnPath dengan account_action", async () => {
    await login();
    const url = await mulai("?action=update-password&return_to=%2F%2Fevil.contoh.invalid%2Fx");
    const r = await browser.send(routes.callback.GET, `/auth/callback${op.authorize(url, SUB_A)}&kc_action_status=success`);
    expect(r.res.headers.get("location")).toBe("/?account_action=success");
  });

  test("NEGATIF transaksi tersegel yang diubah (kc_action lain, tanpa reauth_sub, bersama max_age) ditolak saat callback", async () => {
    for (const ubah of [
      { kc_action: "delete_account", reauth_sub: SUB_A },
      { kc_action: "UPDATE_PASSWORD" },
      { kc_action: "UPDATE_PASSWORD", reauth_sub: "" },
      { kc_action: "UPDATE_PASSWORD", reauth_sub: SUB_A, max_age: 0 },
      { kc_action: null, reauth_sub: SUB_A },
    ]) {
      const b = new BffBrowser();
      const { url, tx } = await (await core.oidc()).beginLogin("/keamanan-akun");
      const id = await core.sessions.saveLogin({ ...tx, ...ubah } as never);
      b.cookies.set(LOGIN, id);
      const n = op.calls.token_code;
      const r = await b.send(routes.callback.GET, `/auth/callback${op.authorize(url, SUB_A)}&kc_action_status=success`);
      expect(r.res.headers.get("location"), JSON.stringify(ubah)).toBe("/?auth_error=expired");
      expect(b.cookies.has(SID)).toBe(false);
      expect(op.calls.token_code).toBe(n);
    }
  });
});
