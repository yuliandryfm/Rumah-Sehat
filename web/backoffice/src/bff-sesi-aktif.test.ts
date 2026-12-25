import { afterAll, beforeAll, beforeEach, describe, expect, test } from "vitest";
import { cookieNames, createBffCore, createBffRoutes, loadBffConfig, type BffCore, type BffRoutes } from "@rs/bff-auth";
import { BffBrowser, FakeApi, ORIGIN, json } from "../../packages/bff-auth/src/testing/bff-harness.ts";
import { FakeOp } from "../../packages/bff-auth/src/testing/fake-op.ts";
import { TestClock, testEnv, testSecrets } from "../../packages/bff-auth/src/testing/fixtures.ts";
import { MemoryBackend } from "../../packages/bff-auth/src/testing/memory-backend.ts";
import { RC } from "@rs/api-client";
import { BFF_APP, OPSI_ROUTES } from "./lib/server/bff.ts";

/**
 * US-110 bagian Back Office: perilaku BFF backoffice dengan opsi RUNTIME (`OPSI_ROUTES`) terhadap authorization server
 * tiruan dan API Rust tiruan.
 * - AC2/AC3: API menjawab 401 `2008` (autentikasi lebih dari 5 menit) untuk mengakhiri sesi lain; sesi BFF dipertahankan
 *   dan `/auth/login?reauth=1` meminta login ulang `max_age=0`.
 * - AC6: sesi yang diakhiri dari perangkat lain ditolak API 401 `2001`; BFF mengakhiri sesi web (cookie dihapus) dan
 *   permintaan berikutnya ditolak tanpa diteruskan ke API.
 */
const CLIENT_ID = "rs-backoffice-bff";
const secrets = testSecrets();
const op = new FakeOp({ clientId: CLIENT_ID, clientSecret: secrets.oidcClientSecret.expose(), redirectUri: `${ORIGIN}/auth/callback` });
const api = new FakeApi();
const { session: SID } = cookieNames(BFF_APP);
const AKHIRI = "/bff/backoffice/v1/me/sessions/0b6f1a8e-3c1d-4d7e-9a55-2c8f1e0d9b11";

let clock: TestClock;
let backend: MemoryBackend;
let core: BffCore;
let routes: BffRoutes;
let browser: BffBrowser;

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
    loadBffConfig(
      testEnv({
        BFF_APP_NAME: BFF_APP,
        BFF_OIDC_ISSUER: op.issuer,
        BFF_OIDC_CLIENT_ID: CLIENT_ID,
        BFF_API_BASE_URL: `${api.url}/`,
        BFF_OPENBAO_KV_PATH: "rs/bff/backoffice",
      }),
    ),
    { secrets, backend, now: clock.now },
  );
  routes = createBffRoutes(() => Promise.resolve(core), OPSI_ROUTES);
  browser = new BffBrowser();
  api.requests.length = 0;
  api.next = null;
});

async function login(): Promise<string> {
  const r1 = await browser.send(routes.login.GET, "/auth/login");
  const search = op.authorize(new URL(r1.res.headers.get("location") ?? ""));
  await browser.send(routes.callback.GET, `/auth/callback${search}`);
  const st = await browser.send(routes.session.GET, "/auth/session");
  return (json(st.body)["data"] as { csrf_token: string }).csrf_token;
}

const akhiri = (csrf: string) =>
  browser.send(routes.proxy.DELETE, AKHIRI, { method: "DELETE", headers: { "x-csrf-token": csrf, origin: ORIGIN } });

const galat = (rc: string, message: string) => ({
  status: 401,
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ metadata: { rc, message }, data: {} }),
});

describe("BFF backoffice: perangkat dan sesi aktif (US-110)", () => {
  test("AC2: 401 2008 mempertahankan sesi BFF; reauth=1 meminta login ulang max_age=0", async () => {
    expect(OPSI_ROUTES.keepSessionOnReauthRequired).toBe(true);
    const csrf = await login();
    const sid = browser.cookies.get(SID) ?? "";
    api.next = galat(RC.autentikasiUlang, "Autentikasi ulang diperlukan");
    const r = await akhiri(csrf);
    expect(r.res.status).toBe(401);
    expect(json(r.body)["metadata"]).toMatchObject({ rc: RC.autentikasiUlang });
    expect(api.requests.at(-1)?.method).toBe("DELETE");
    expect(api.requests.at(-1)?.path).toBe("/backoffice/v1/me/sessions/0b6f1a8e-3c1d-4d7e-9a55-2c8f1e0d9b11");
    expect(browser.cookies.get(SID)).toBe(sid);
    const r1 = await browser.send(routes.login.GET, "/auth/login?reauth=1&return_to=%2Fakun%2Fsesi");
    const url = new URL(r1.res.headers.get("location") ?? "");
    expect(url.searchParams.get("max_age")).toBe("0");
    const r2 = await browser.send(routes.callback.GET, `/auth/callback${op.authorize(url)}`);
    expect(r2.res.headers.get("location")).toBe("/akun/sesi");
  });

  test("NEGATIF AC6: sesi dicabut dari perangkat lain (401 2001) mengakhiri sesi BFF; permintaan berikutnya tidak diteruskan", async () => {
    const csrf = await login();
    expect(browser.cookies.get(SID)).toBeTruthy();
    api.next = galat(RC.belumLogin, "Belum login atau sesi berakhir");
    const r = await browser.send(routes.proxy.GET, "/bff/backoffice/v1/me", { headers: { "x-csrf-token": csrf } });
    expect(r.res.status).toBe(401);
    expect(r.setCookies.some((c) => c.startsWith(`${SID}=;`))).toBe(true);
    const sebelum = api.requests.length;
    api.next = null;
    const r2 = await browser.send(routes.proxy.GET, "/bff/backoffice/v1/me", { headers: { "x-csrf-token": csrf } });
    expect(r2.res.status).toBe(401);
    expect(api.requests.length).toBe(sebelum);
  });

  test("NEGATIF: opsi aktivasi tertunda (khusus korporat) tetap mati di backoffice", () => {
    expect("keepSessionOnPendingActivation" in OPSI_ROUTES).toBe(false);
  });
});
