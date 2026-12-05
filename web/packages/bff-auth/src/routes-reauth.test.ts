// A32-T15 bagian P5 (TD-247): login ulang `max_age=0` dan sesi BFF tetap pada 401 `2008`. Termasuk skenario negatif
// T1 dari review keamanan rancangan S-02 dan S-07: subjek berbeda, `max_age` selain 0, `reauth_sub` hilang atau
// kosong, `max_age` di query callback diabaikan, envelope 401 palsu, dan 401 berkode lain.

import { afterAll, beforeAll, beforeEach, describe, expect, test } from "vitest";
import { loadBffConfig } from "./config.ts";
import { createBffCore, type BffCore } from "./core.ts";
import { createBffRoutes, type BffLogger, type BffRoutes } from "./routes.ts";
import { BffBrowser, FakeApi, ORIGIN, expectNoSecrets, json, type Sent } from "./testing/bff-harness.ts";
import { FakeOp, type AuthorizeOptions } from "./testing/fake-op.ts";
import { TestClock, testEnv, testSecrets } from "./testing/fixtures.ts";
import { MemoryBackend } from "./testing/memory-backend.ts";

const secrets = testSecrets();
const op = new FakeOp({
  clientId: "rs-korporat-bff",
  clientSecret: secrets.oidcClientSecret.expose(),
  redirectUri: `${ORIGIN}/auth/callback`,
});
const api = new FakeApi();
const SID = "__Host-rs_backoffice_sid";
const LOGIN = "__Host-rs_backoffice_login";
const SUB_A = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
const SUB_B = "0193a1b2-0000-7000-8000-00000000000b";
const ENVELOPE_2008 = '{"metadata":{"rc":"2008","message":"Autentikasi ulang diperlukan"},"data":{}}';
const detik = (): number => Math.floor(Date.now() / 1000);

let clock: TestClock;
let backend: MemoryBackend;
let core: BffCore;
/** Rute dengan opsi korporat (`keepSessionOnReauthRequired`). */
let routes: BffRoutes;
/** Rute tanpa opsi (aplikasi lain, misalnya backoffice). */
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
    loadBffConfig(testEnv({ BFF_OIDC_ISSUER: op.issuer, BFF_OIDC_CLIENT_ID: "rs-korporat-bff", BFF_API_BASE_URL: `${api.url}/` })),
    { secrets, backend, now: clock.now },
  );
  const dasar = { allowedApiPrefixes: ["v1/corporate/"], upstreamTimeoutMs: 1_000, maxBodyBytes: 1024, logger } as const;
  routes = createBffRoutes(() => Promise.resolve(core), {
    ...dasar,
    keepSessionOnPendingActivation: true,
    keepSessionOnReauthRequired: true,
  });
  routesPolos = createBffRoutes(() => Promise.resolve(core), dasar);
  browser = new BffBrowser();
  events.length = 0;
  api.next = null;
  op.failLogoutWith = null;
});

/** Mulai login (biasa atau ulang); mengembalikan URL otorisasi. */
async function mulai(query: string, r: BffRoutes = routes): Promise<URL> {
  const res = await browser.send(r.login.GET, `/auth/login${query}`);
  expect(res.res.status).toBe(303);
  return new URL(res.res.headers.get("location") ?? "");
}

/** Login lengkap sebagai `sub`; mengembalikan token CSRF. */
async function login(sub = SUB_A): Promise<string> {
  const url = await mulai("?return_to=%2Fkelola-hr");
  await browser.send(routes.callback.GET, `/auth/callback${op.authorize(url, sub)}`);
  const st = await browser.send(routes.session.GET, "/auth/session");
  return (json(st.body)["data"] as { csrf_token: string }).csrf_token;
}

/** Login ulang (`reauth=1`) sampai callback; mengembalikan respons callback. */
async function loginUlang(sub: string, opts: AuthorizeOptions = {}, tambahanQueryCallback = ""): Promise<Sent> {
  const url = await mulai("?reauth=1&return_to=%2Fkelola-hr%2Fpemulihan-akses");
  return browser.send(routes.callback.GET, `/auth/callback${op.authorize(url, sub, opts)}${tambahanQueryCallback}`);
}

const kunciSesi = (): string[] => backend.keys().filter((k) => k.includes(":s:"));
const sesiDihapus = (r: Sent): boolean => r.setCookies.some((c) => c.startsWith(`${SID}=;`));
const rc = (r: Sent): unknown => (json(r.body)["metadata"] as Record<string, unknown>)["rc"];

describe("login ulang max_age=0 (trace: TD-247, ADR-032 butir 7.3 J1, ADR-011 butir 9, KEPUTUSAN-910)", () => {
  test("reauth=1 dengan sesi aktif → URL otorisasi memuat max_age=0; transaksi tersegel berisi max_age 0 dan reauth_sub dari sesi server", async () => {
    await login();
    const url = await mulai("?reauth=1&return_to=%2Fkelola-hr%2Fpemulihan-akses");
    expect(url.searchParams.get("max_age")).toBe("0");
    const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
    expect(tx).toMatchObject({ max_age: 0, reauth_sub: SUB_A, return_to: "/kelola-hr/pemulihan-akses" });
  });

  test("tanpa reauth → URL dan transaksi tidak berubah (tanpa max_age, tanpa reauth_sub)", async () => {
    await login();
    const url = await mulai("?return_to=%2Fkelola-hr");
    expect(url.searchParams.has("max_age")).toBe(false);
    const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
    expect(tx).not.toBeNull();
    expect(Object.keys(tx ?? {}).sort()).toEqual(["code_verifier", "nonce", "return_to", "state"]);
  });

  test.each([["?reauth=2"], ["?reauth=true"], ["?reauth="], ["?reauth=1&reauth=1"], ["?REAUTH=1"], ["?reauth=%201"]])(
    "nilai reauth tidak persis satu `1` (%s) → diabaikan, login biasa",
    async (q) => {
      await login();
      const url = await mulai(q);
      expect(url.searchParams.has("max_age")).toBe(false);
      const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
      expect(tx).not.toHaveProperty("max_age");
      expect(tx).not.toHaveProperty("reauth_sub");
    },
  );

  test("reauth_sub tidak pernah diambil dari query: reauth_sub/sub di URL diabaikan", async () => {
    await login();
    await mulai(`?reauth=1&reauth_sub=${SUB_B}&sub=${SUB_B}`);
    const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
    expect(tx).toMatchObject({ reauth_sub: SUB_A });
  });

  test("reauth=1 tanpa sesi aktif → tetap max_age=0 tanpa reauth_sub; diperlakukan sebagai login biasa", async () => {
    const url = await mulai("?reauth=1&return_to=%2Fkelola-hr%2Fpemulihan-akses");
    expect(url.searchParams.get("max_age")).toBe("0");
    const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
    expect(tx).toMatchObject({ max_age: 0 });
    expect(tx).not.toHaveProperty("reauth_sub");
    // Alur penuh: subjek apa pun diterima (tidak ada subjek lama untuk dibandingkan), auth_time tetap wajib segar.
    const url2 = await mulai("?reauth=1&return_to=%2Fkelola-hr%2Fpemulihan-akses");
    const r = await browser.send(routes.callback.GET, `/auth/callback${op.authorize(url2, SUB_B)}`);
    expect(r.res.headers.get("location")).toBe("/kelola-hr/pemulihan-akses");
    expect(browser.cookies.has(SID)).toBe(true);
  });

  test("reauth=1 dengan sesi kedaluwarsa (tidak aktif 30 menit) → tanpa reauth_sub", async () => {
    await login();
    clock.advance(30 * 60_000);
    await mulai("?reauth=1");
    const tx = await core.sessions.takeLogin(browser.cookies.get(LOGIN));
    expect(tx).toMatchObject({ max_age: 0 });
    expect(tx).not.toHaveProperty("reauth_sub");
  });

  test("reauth=1 dengan return_to=//evil → defaultReturnPath", async () => {
    await login();
    const url = await mulai("?reauth=1&return_to=%2F%2Fevil.contoh.invalid%2Fx");
    const r = await browser.send(routes.callback.GET, `/auth/callback${op.authorize(url, SUB_A)}`);
    expect(r.res.headers.get("location")).toBe("/");
  });

  test("subjek sama + auth_time segar → sesi baru ber-ID baru, sesi lama dihapus, kembali ke return_to; token tidak bocor", async () => {
    await login();
    const lama = browser.cookies.get(SID) ?? "";
    const r = await loginUlang(SUB_A);
    expect(r.res.status).toBe(303);
    expect(r.res.headers.get("location")).toBe("/kelola-hr/pemulihan-akses");
    const baru = browser.cookies.get(SID) ?? "";
    expect(baru).not.toBe("");
    expect(baru).not.toBe(lama);
    expect((await core.sessions.load(lama)).status).toBe("absent");
    expect((await core.sessions.load(baru)).status).toBe("active");
    expectNoSecrets(browser.responses, op.issuedSecrets);
  });

  test("NEGATIF subjek berbeda → sesi lama diakhiri, tanpa sesi baru, token baru di-logout di Keycloak, log bff_reauth_subject_mismatch", async () => {
    // Authorization server tiruan dipakai bersama antar-test: mulai dari nol sesi SSO.
    op.revokeAllSessions();
    await login(SUB_A);
    const lama = browser.cookies.get(SID) ?? "";
    const logoutSebelum = op.calls.logout;
    const r = await loginUlang(SUB_B);
    expect(r.res.status).toBe(303);
    expect(r.res.headers.get("location")).toBe("/?auth_error=failed");
    expect(sesiDihapus(r)).toBe(true);
    expect(browser.cookies.has(SID)).toBe(false);
    expect((await core.sessions.load(lama)).status).toBe("absent");
    expect(kunciSesi()).toEqual([]);
    // Sesi SSO akun B tidak tertinggal di peramban bersama.
    expect(op.calls.logout).toBe(logoutSebelum + 1);
    expect([...op.sessions.values()].includes(SUB_B)).toBe(false);
    const e = events.find((x) => x.event === "bff_reauth_subject_mismatch");
    expect(e?.kind).toBe("security");
    // Log tanpa subjek, token, atau ID sesi.
    expect(JSON.stringify(events)).not.toContain(SUB_B);
    expect(JSON.stringify(events)).not.toContain(lama);
    expectNoSecrets(browser.responses, op.issuedSecrets);
  });

  test("NEGATIF subjek berbeda dan logout Keycloak gagal → tanpa sesi, browser diarahkan ke end_session_endpoint (hanya client_id), kegagalan dicatat", async () => {
    await login(SUB_A);
    const url = await mulai("?reauth=1");
    const search = op.authorize(url, SUB_B);
    op.failLogoutWith = 500;
    const r = await browser.send(routes.callback.GET, `/auth/callback${search}`);
    const loc = new URL(r.res.headers.get("location") ?? "");
    expect(`${loc.origin}${loc.pathname}`).toBe(`${op.issuer}/protocol/openid-connect/logout`);
    expect([...loc.searchParams.keys()]).toEqual(["client_id"]);
    expect(browser.cookies.has(SID)).toBe(false);
    expect(kunciSesi()).toEqual([]);
    expect(events.some((x) => x.event === "bff_reauth_subject_mismatch")).toBe(true);
    expect(events.some((x) => x.event === "bff_keycloak_logout_failed")).toBe(true);
  });

  test("NEGATIF transaksi max_age=0 dan ID token tanpa auth_time → ditolak ke /masuk-gagal (auth_error=failed), tanpa sesi baru", async () => {
    await login();
    const lama = browser.cookies.get(SID) ?? "";
    const r = await loginUlang(SUB_A, { authTime: null });
    expect(r.res.headers.get("location")).toBe("/?auth_error=failed");
    expect(browser.cookies.get(SID)).toBe(lama);
    expect(kunciSesi()).toHaveLength(1);
    expect(events.some((x) => x.event === "bff_login_rejected" && x.fields["reason"] === "rejected")).toBe(true);
  });

  test("NEGATIF auth_time lama (120 detik) → ditolak; sesi lama tidak diganti", async () => {
    await login();
    const lama = browser.cookies.get(SID) ?? "";
    const r = await loginUlang(SUB_A, { authTime: detik() - 120 });
    expect(r.res.headers.get("location")).toBe("/?auth_error=failed");
    expect(browser.cookies.get(SID)).toBe(lama);
  });

  test("toleransi jam bawaan oauth4webapi 3.8.8 (30 detik) tidak dilonggarkan: auth_time 10 detik lalu diterima, 45 detik lalu ditolak", async () => {
    await login();
    expect((await loginUlang(SUB_A, { authTime: detik() - 10 })).res.headers.get("location")).toBe("/kelola-hr/pemulihan-akses");
    expect((await loginUlang(SUB_A, { authTime: detik() - 45 })).res.headers.get("location")).toBe("/?auth_error=failed");
  });

  test("NEGATIF max_age di query callback diabaikan: transaksi max_age=0 + query max_age=86400 + auth_time lama → tetap ditolak", async () => {
    await login();
    const r = await loginUlang(SUB_A, { authTime: detik() - 3600 }, "&max_age=86400");
    expect(r.res.headers.get("location")).toBe("/?auth_error=failed");
  });

  test("NEGATIF max_age di query callback login biasa tidak memicu atau mengubah pemeriksaan (maxAge hanya dari transaksi)", async () => {
    const url = await mulai("?return_to=%2Fkelola-hr");
    const r = await browser.send(routes.callback.GET, `/auth/callback${op.authorize(url, SUB_A, { authTime: null })}&max_age=0`);
    expect(r.res.headers.get("location")).toBe("/kelola-hr");
    expect(browser.cookies.has(SID)).toBe(true);
  });

  test("NEGATIF transaksi tersegel dengan max_age selain 0 atau reauth_sub kosong ditolak saat callback (gagal-tertutup)", async () => {
    for (const ubah of [{ max_age: 300 }, { max_age: "0" }, { max_age: 0, reauth_sub: "" }, { reauth_sub: SUB_A }]) {
      const b = new BffBrowser();
      const { url, tx } = await (await core.oidc()).beginLogin("/kelola-hr");
      const id = await core.sessions.saveLogin({ ...tx, ...ubah } as never);
      b.cookies.set(LOGIN, id);
      const n = op.calls.token_code;
      const r = await b.send(routes.callback.GET, `/auth/callback${op.authorize(url, SUB_A, { authTime: detik() })}`);
      expect(r.res.headers.get("location"), JSON.stringify(ubah)).toBe("/?auth_error=expired");
      expect(b.cookies.has(SID)).toBe(false);
      expect(op.calls.token_code).toBe(n);
    }
  });
});

describe("sesi tetap pada 401 2008 (trace: TD-247, docs/05-response-codes.md 2008, review keamanan S-07)", () => {
  const ambil = (r: BffRoutes, csrf: string): Promise<Sent> =>
    browser.send(r.proxy.POST, "/bff/v1/corporate/access-recovery-requests/0193a1b2-0000-7000-8000-000000000001/peer-responses", {
      method: "POST",
      headers: { "x-csrf-token": csrf, "content-type": "application/json", origin: ORIGIN },
      body: '{"response":"confirm"}',
    });

  test("dengan opsi: 401 envelope sah 2008 → kode diteruskan, sesi BFF dipertahankan, log bff_session_kept reauth_required", async () => {
    const csrf = await login();
    api.next = { status: 401, headers: { "content-type": "application/json" }, body: ENVELOPE_2008 };
    const r = await ambil(routes, csrf);
    expect(r.res.status).toBe(401);
    expect(rc(r)).toBe("2008");
    expect(sesiDihapus(r)).toBe(false);
    expect(events.some((e) => e.event === "bff_session_kept" && e.fields["reason"] === "reauth_required")).toBe(true);
    expect(events.some((e) => e.event === "bff_session_revoked")).toBe(false);
    api.next = null;
    const n = api.requests.length;
    expect((await ambil(routes, csrf)).res.status).toBe(200);
    expect(api.requests.length).toBe(n + 1);
  });

  test("NEGATIF tanpa opsi (backoffice): 401 2008 mengakhiri sesi BFF", async () => {
    const csrf = await login();
    api.next = { status: 401, headers: { "content-type": "application/json" }, body: ENVELOPE_2008 };
    const r = await ambil(routesPolos, csrf);
    expect(r.res.status).toBe(401);
    expect(rc(r)).toBe("2008");
    expect(sesiDihapus(r)).toBe(true);
    expect(events.some((e) => e.event === "bff_session_kept")).toBe(false);
  });

  test("NEGATIF hanya opsi 2008 (tanpa opsi 2007): 401 2007 tetap mengakhiri sesi", async () => {
    const r2 = createBffRoutes(() => Promise.resolve(core), {
      allowedApiPrefixes: ["v1/corporate/"],
      keepSessionOnReauthRequired: true,
      logger,
    });
    const csrf = await login();
    api.next = { status: 401, headers: { "content-type": "application/json" }, body: '{"metadata":{"rc":"2007","message":"Aktivasi akun belum selesai"},"data":{}}' };
    const r = await ambil(r2, csrf);
    expect(sesiDihapus(r)).toBe(true);
  });

  test.each([
    ["bukan JSON (text/html)", "text/html", "2008"],
    ["JSON tanpa content-type JSON", "text/plain", ENVELOPE_2008],
    ["rc angka", "application/json", '{"metadata":{"rc":2008,"message":"x"},"data":{}}'], // rc-uji-negatif
    ["tanpa message", "application/json", '{"metadata":{"rc":"2008"},"data":{}}'], // rc-uji-negatif
    ["message kosong", "application/json", '{"metadata":{"rc":"2008","message":""},"data":{}}'], // rc-uji-negatif
    ["rc di luar metadata", "application/json", '{"rc":"2008","message":"x"}'], // rc-uji-negatif
    ["errors tidak sah", "application/json", '{"metadata":{"rc":"2008","message":"x","errors":[{"field":"a"}]},"data":{}}'], // rc-uji-negatif
    ["rc berspasi", "application/json", '{"metadata":{"rc":" 2008","message":"x"},"data":{}}'], // rc-uji-negatif
    ["JSON rusak", "application/json", '{"metadata":{"rc":"2008"'], // rc-uji-negatif
    ["isi lebih dari 64 KiB", "application/json", `{"metadata":{"rc":"2008","message":"x"},"data":{"p":"${"a".repeat(70_000)}"}}`], // rc-uji-negatif
  ])("NEGATIF dengan opsi: envelope 401 palsu (%s) → sesi diakhiri (gagal-tertutup)", async (_n, ct, body) => {
    const csrf = await login();
    api.next = { status: 401, headers: { "content-type": ct }, body };
    const r = await ambil(routes, csrf);
    expect(r.res.status).toBe(401);
    expect(rc(r)).toBe("2001");
    expect(sesiDihapus(r)).toBe(true);
    expect(events.some((e) => e.event === "bff_session_kept")).toBe(false);
  });

  test.each([
    ["2001", '{"metadata":{"rc":"2001","message":"Belum login atau sesi berakhir"},"data":{}}', "2001"],
    ["2004", '{"metadata":{"rc":"2004","message":"Akun nonaktif"},"data":{}}', "2004"],
    ["2999 tidak terdaftar", '{"metadata":{"rc":"2999","message":"x"},"data":{}}', "2001"], // rc-uji-negatif
    ["3001 (bukan kode 401)", '{"metadata":{"rc":"3001","message":"Data tidak ditemukan"},"data":{}}', "2001"],
  ])("NEGATIF dengan opsi: 401 berkode lain (%s) → sesi diakhiri; kode diteruskan sehingga klien dapat membuang niat (S-07)", async (_n, body, hasil) => {
    const csrf = await login();
    api.next = { status: 401, headers: { "content-type": "application/json" }, body };
    const r = await ambil(routes, csrf);
    expect(r.res.status).toBe(401);
    expect(rc(r)).toBe(hasil);
    expect(sesiDihapus(r)).toBe(true);
  });

  test("NEGATIF dengan opsi: 2008 pada status selain 401 → tanpa perlakuan khusus (bukan envelope sah, kode tidak diteruskan)", async () => {
    const csrf = await login();
    for (const status of [403, 409]) {
      api.next = { status, headers: { "content-type": "application/json" }, body: '{"metadata":{"rc":"2008","message":"x"},"data":{}}' }; // rc-uji-negatif
      const r = await ambil(routes, csrf);
      expect(r.res.status).toBe(status);
      expect(rc(r)).not.toBe("2008");
      expect(sesiDihapus(r)).toBe(false);
    }
    expect(events.some((e) => e.event === "bff_session_kept")).toBe(false);
  });
});
