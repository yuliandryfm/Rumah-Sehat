// Log diagnosis durasi keluar `bff_logout_timing` (laporan owner: keluar web korporat lama). Jam monoton disuntik
// (`monotonicNow`) dan dimajukan hanya di dalam langkah yang dibungkus, sehingga durasi tiap langkah pasti. Termasuk
// jalur negatif: tanpa sesi, CSRF ditolak, token tidak terbuka, discovery gagal, Keycloak gagal, Valkey gagal. Perilaku
// keamanan keluar (sesi server diakhiri lebih dulu, cadangan end_session) diperiksa ulang di setiap jalur.

import { afterAll, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { loadBffConfig } from "./config.ts";
import { createBffCore, type BffCore } from "./core.ts";
import { createBffRoutes, jsonLogger, type BffLogger, type BffRoutes } from "./routes.ts";
import { BffBrowser, ORIGIN, json, type Sent } from "./testing/bff-harness.ts";
import { FakeOp } from "./testing/fake-op.ts";
import { TestClock, testEnv, testSecrets } from "./testing/fixtures.ts";
import { MemoryBackend } from "./testing/memory-backend.ts";
import { OidcError } from "./oidc.ts";

const secrets = testSecrets();
const op = new FakeOp({
  clientId: "rs-backoffice-bff",
  clientSecret: secrets.oidcClientSecret.expose(),
  redirectUri: `${ORIGIN}/auth/callback`,
});
const SID = "__Host-rs_backoffice_sid";
const STEP_KEYS = ["session_load_ms", "token_read_ms", "session_destroy_ms", "oidc_client_ms", "keycloak_logout_ms"];

/** Jam monoton tiruan: hanya bergerak bila test memajukannya. */
class MonoClock {
  t = 1_000.25;
  readonly now = (): number => this.t;
  advance(ms: number): void {
    this.t += ms;
  }
}

let clock: TestClock;
let mono: MonoClock;
let core: BffCore;
let routes: BffRoutes;
let browser: BffBrowser;
const events: { kind: string; event: string; fields: Readonly<Record<string, string>> }[] = [];
const logger: BffLogger = {
  security: (event, fields) => events.push({ kind: "security", event, fields }),
  error: (event, fields) => events.push({ kind: "error", event, fields }),
  info: (event, fields) => events.push({ kind: "info", event, fields }),
};

beforeAll(async () => {
  await op.start();
});

afterAll(async () => {
  await op.stop();
});

beforeEach(async () => {
  clock = new TestClock(Date.now());
  mono = new MonoClock();
  core = await createBffCore(loadBffConfig(testEnv({ BFF_OIDC_ISSUER: op.issuer })), {
    secrets,
    backend: new MemoryBackend(clock.now),
    now: clock.now,
  });
  routes = createBffRoutes(() => Promise.resolve(core), {
    allowedApiPrefixes: ["v1/admin/"],
    logger,
    monotonicNow: mono.now,
  });
  browser = new BffBrowser();
  events.length = 0;
  op.failLogoutWith = null;
});

async function login(): Promise<string> {
  const r1 = await browser.send(routes.login.GET, "/auth/login");
  const search = op.authorize(new URL(r1.res.headers.get("location") ?? ""));
  await browser.send(routes.callback.GET, `/auth/callback${search}`);
  const st = await browser.send(routes.session.GET, "/auth/session");
  return (json(st.body)["data"] as { csrf_token: string }).csrf_token;
}

/**
 * Membungkus langkah inti supaya jam monoton maju sejumlah tertentu di dalam setiap langkah: muat sesi 7, buka token
 * 3, akhiri sesi 11, klien OIDC 13, panggilan logout Keycloak 17. Dipasang SETELAH login.
 */
function slowSteps(): void {
  const s = core.sessions;
  const load = s.load.bind(s);
  const tokens = s.tokens.bind(s);
  const destroy = s.destroy.bind(s);
  s.load = async (id) => {
    mono.advance(7);
    return load(id);
  };
  s.tokens = async (session) => {
    mono.advance(3);
    return tokens(session);
  };
  s.destroy = async (id) => {
    mono.advance(11);
    return destroy(id);
  };
  const oidc = core.oidc.bind(core);
  core.oidc = async () => {
    mono.advance(13);
    const client = await oidc();
    const logout = client.logout.bind(client);
    client.logout = async (t) => {
      mono.advance(17);
      return logout(t);
    };
    return client;
  };
}

const keluar = (csrf?: string): Promise<Sent> =>
  browser.send(routes.logout.POST, "/auth/logout", {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded", origin: ORIGIN },
    ...(csrf === undefined ? {} : { body: `csrf_token=${csrf}` }),
  });

function timingEvents(): Readonly<Record<string, string>>[] {
  return events.filter((e) => e.event === "bff_logout_timing").map((e) => {
    expect(e.kind).toBe("info");
    return e.fields;
  });
}

describe("log durasi keluar bff_logout_timing", () => {
  test("keluar sukses: satu baris, hasil ok, durasi tiap langkah dan total tepat; tanpa token, ID sesi, CSRF", async () => {
    const csrf = await login();
    const sid = browser.cookies.get(SID) ?? "";
    slowSteps();
    const sso = op.sessions.size;
    const r = await keluar(csrf);
    expect(r.res.status).toBe(303);
    expect(r.res.headers.get("location")).toBe("/");
    expect(op.sessions.size).toBe(sso - 1);
    const t = timingEvents();
    expect(t).toHaveLength(1);
    expect(t[0]).toEqual({
      outcome: "ok",
      session_load_ms: "7",
      token_read_ms: "3",
      session_destroy_ms: "11",
      oidc_client_ms: "13",
      keycloak_logout_ms: "17",
      total_ms: "51",
      correlation_id: r.res.headers.get("x-correlation-id"),
    });
    const text = JSON.stringify(events);
    for (const s of [...op.issuedSecrets, sid, csrf]) {
      expect(text.includes(s)).toBe(false);
    }
  });

  test("tanpa sesi: hasil no_session, hanya durasi muat sesi; Keycloak tidak dipanggil", async () => {
    slowSteps();
    const n = op.calls.logout;
    const r = await keluar();
    expect(r.res.status).toBe(303);
    expect(op.calls.logout).toBe(n);
    expect(timingEvents()).toEqual([
      { outcome: "no_session", session_load_ms: "7", total_ms: "7", correlation_id: r.res.headers.get("x-correlation-id") },
    ]);
  });

  test("CSRF ditolak: hasil csrf_rejected, sesi tetap, tanpa langkah akhiri sesi", async () => {
    await login();
    slowSteps();
    const r = await keluar("csrf-salah");
    expect(r.res.status).toBe(403);
    const t = timingEvents();
    expect(t).toHaveLength(1);
    expect(t[0]?.["outcome"]).toBe("csrf_rejected");
    expect(t[0]?.["session_load_ms"]).toBe("7");
    expect(t[0]?.["session_destroy_ms"]).toBeUndefined();
    expect((await core.sessions.load(browser.cookies.get(SID))).status).toBe("active");
  });

  test("token tidak dapat dibuka: hasil token_unreadable, sesi server tetap diakhiri, Keycloak tidak dipanggil", async () => {
    const csrf = await login();
    const sid = browser.cookies.get(SID) ?? "";
    slowSteps();
    core.sessions.tokens = () => Promise.reject(new Error("jwe rusak"));
    const n = op.calls.logout;
    const r = await keluar(csrf);
    expect(r.res.status).toBe(303);
    expect(r.res.headers.get("location")).toBe("/");
    expect(op.calls.logout).toBe(n);
    expect((await core.sessions.load(sid)).status).toBe("absent");
    const t = timingEvents();
    expect(t).toHaveLength(1);
    expect(t[0]).toMatchObject({ outcome: "token_unreadable", session_load_ms: "7", token_read_ms: "0", session_destroy_ms: "11", total_ms: "18" });
    expect(t[0]?.["oidc_client_ms"]).toBeUndefined();
  });

  test("Keycloak menolak logout: hasil keycloak_failed (rejected), langkah gagal keycloak_logout, cadangan end_session", async () => {
    const csrf = await login();
    const sid = browser.cookies.get(SID) ?? "";
    slowSteps();
    op.failLogoutWith = 500;
    const r = await keluar(csrf);
    expect(r.res.status).toBe(303);
    const loc = new URL(r.res.headers.get("location") ?? "");
    expect(`${loc.origin}${loc.pathname}`).toBe(`${op.issuer}/protocol/openid-connect/logout`);
    expect((await core.sessions.load(sid)).status).toBe("absent");
    expect(events.some((e) => e.event === "bff_keycloak_logout_failed" && e.fields["reason"] === "rejected")).toBe(true);
    const t = timingEvents();
    expect(t).toHaveLength(1);
    expect(t[0]).toMatchObject({
      outcome: "keycloak_failed",
      keycloak_error: "rejected",
      failed_step: "keycloak_logout",
      fallback: "end_session",
      oidc_client_ms: "13",
      keycloak_logout_ms: "17",
      total_ms: "51",
    });
  });

  test("klien OIDC tidak tersedia (discovery gagal): hasil keycloak_failed, langkah gagal oidc_client, tanpa cadangan", async () => {
    const csrf = await login();
    const sid = browser.cookies.get(SID) ?? "";
    slowSteps();
    core.oidc = () => {
      mono.advance(5);
      return Promise.reject(new OidcError("unavailable", "discovery OIDC: Keycloak tidak dapat dihubungi"));
    };
    const r = await keluar(csrf);
    expect(r.res.status).toBe(303);
    expect(r.res.headers.get("location")).toBe("/");
    expect((await core.sessions.load(sid)).status).toBe("absent");
    const t = timingEvents();
    expect(t).toHaveLength(1);
    expect(t[0]).toMatchObject({
      outcome: "keycloak_failed",
      keycloak_error: "unavailable",
      failed_step: "oidc_client",
      fallback: "none",
      oidc_client_ms: "5",
    });
    expect(t[0]?.["keycloak_logout_ms"]).toBeUndefined();
  });

  test("Valkey gagal saat mengakhiri sesi: hasil error (satu baris), respons 503", async () => {
    const csrf = await login();
    slowSteps();
    core.sessions.destroy = () => {
      mono.advance(2);
      return Promise.reject(new Error("valkey putus"));
    };
    const r = await keluar(csrf);
    expect(r.res.status).toBe(503);
    const t = timingEvents();
    expect(t).toHaveLength(1);
    expect(t[0]).toMatchObject({ outcome: "error", session_destroy_ms: "2" });
    expect(Object.keys(t[0] ?? {}).filter((k) => STEP_KEYS.includes(k)).sort()).toEqual(
      ["session_destroy_ms", "session_load_ms", "token_read_ms"],
    );
  });

  test("logger tanpa method info tetap sah: keluar berjalan normal tanpa baris durasi", async () => {
    const r2 = createBffRoutes(() => Promise.resolve(core), {
      allowedApiPrefixes: ["v1/admin/"],
      logger: {
        security: (event, fields) => {
          logger.security(event, fields);
        },
        error: (event, fields) => {
          logger.error(event, fields);
        },
      },
    });
    const r = await browser.send(r2.logout.POST, "/auth/logout", { method: "POST" });
    expect(r.res.status).toBe(303);
    expect(timingEvents()).toHaveLength(0);
  });
});

describe("jsonLogger", () => {
  test("info ditulis ke aliran application dengan level info", () => {
    const tulis = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    try {
      jsonLogger("korporat").info?.("bff_logout_timing", { outcome: "ok", total_ms: "12", correlation_id: "c" });
      expect(tulis).toHaveBeenCalledTimes(1);
      const baris = JSON.parse(String(tulis.mock.calls[0]?.[0])) as Record<string, unknown>;
      expect(baris).toMatchObject({
        level: "info",
        log_stream: "application",
        app: "bff-korporat",
        event: "bff_logout_timing",
        outcome: "ok",
        total_ms: "12",
        correlation_id: "c",
      });
    } finally {
      tulis.mockRestore();
    }
  });
});
