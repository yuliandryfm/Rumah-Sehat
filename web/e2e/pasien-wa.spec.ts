// CR-048 P2: uji ujung ke ujung pasien dengan kode WhatsApp (B48-T2/T3 login, B48-T5 nomor di formulir daftar;
// KEPUTUSAN-1340..1354). Aplikasi pasien adalah aplikasi mobile di repositori terpisah (CR-019), jadi "aplikasi" di sini
// diperankan test: pendaftaran lewat `POST /patient/v1/registrations` (kontrak `openapi/pasien.json`), login lewat
// halaman Keycloak realm `pasien` di peramban dengan klien publik `rs-pasien-mobile` (Authorization Code + PKCE S256,
// redirect skema aplikasi sintetis ditangkap dari header Location), token ditukar seperti aplikasi.
//
// Alur: daftar dengan nomor WhatsApp → worker IdP membuat pengguna dengan `rs_wa_phone_pending` dari penyangga
// terenkripsi → email aktivasi → verifikasi email, atur password, langkah `confirm` rs-wa-enroll (empat digit terakhir
// nomor formulir) → kode dari otp-relay ke nomor itu → login PKCE (password + kode WhatsApp) → profil → logout →
// token lama dan refresh token ditolak → audit E-04/E-01/E-03 tanpa nomor, password, atau kode.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh pasien-wa.spec.ts` (stack sekali pakai yang sama; KEPUTUSAN-816,
// KEPUTUSAN-820), bukan oleh vitest atau scripts/verify.sh. Kode WhatsApp tetap, password, nomor, dan token hanya di
// memori proses test; tidak dicetak, tidak di argumen proses.

import { createHash, randomBytes } from "node:crypto";
import { expect, test, type Page } from "@playwright/test";
import { aktivasiDariEmail, isiLoginKeycloak, jeda } from "./lib/alur.ts";
import { atributPengguna, emailAcak, passwordAcak, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, isiKodeWa, nomorSintetis, type Akun } from "./lib/mfa.ts";

test.describe.configure({ mode: "serial" });

const KLIEN = "rs-pasien-mobile";
const NAMA = "Siti Pasien Sintetis";

interface Token {
  readonly access: string;
  readonly refresh: string;
}

const pasien: Akun = akunBaru(emailAcak("pasien-wa"), passwordAcak());
let accountId = "";
let token: Token | null = null;

const oidc = (jalur: string): string => `${E2E.keycloak()}/realms/pasien/protocol/openid-connect/${jalur}`;
const b64url = (b: Buffer): string => b.toString("base64url");

/** Bentuk ketik pengguna dari nomor bentuk simpan +62812xxxxxxxx: `0812-xxxx-xxxx`. */
function bentukKetik(simpan: string): string {
  const lokal = `0${simpan.slice(3)}`;
  return `${lokal.slice(0, 4)}-${lokal.slice(4, 8)}-${lokal.slice(8)}`;
}

async function api(metode: "GET" | "POST", jalur: string, akses?: string, body?: unknown): Promise<{ status: number; teks: string }> {
  const r = await fetch(`${E2E.api()}${jalur}`, {
    method: metode,
    headers: {
      ...(akses === undefined ? {} : { Authorization: `Bearer ${akses}` }),
      ...(body === undefined ? {} : { "Content-Type": "application/json" }),
    },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
  return { status: r.status, teks: await r.text() };
}

/** Login PKCE seperti aplikasi: halaman Keycloak di peramban, redirect skema aplikasi ditangkap, kode ditukar. */
async function loginPkce(page: Page, akun: Akun): Promise<Token> {
  const verifier = b64url(randomBytes(48));
  const challenge = b64url(createHash("sha256").update(verifier).digest());
  const state = b64url(randomBytes(16));
  const redirect = E2E.pasienRedirect();
  const q = new URLSearchParams({
    client_id: KLIEN,
    response_type: "code",
    redirect_uri: redirect,
    scope: "openid",
    code_challenge: challenge,
    code_challenge_method: "S256",
    state,
  });
  // Redirect terakhir menuju skema aplikasi; peramban tidak dapat membukanya, jadi header Location yang dibaca.
  const tujuan = page.waitForResponse((r) => (r.headers()["location"] ?? "").startsWith(redirect), { timeout: 60_000 });
  await page.goto(`${oidc("auth")}?${q.toString()}`);
  await isiLoginKeycloak(page, akun);
  // Faktor kedua WAJIB kode WhatsApp (KEPUTUSAN-1342, KEPUTUSAN-1349), tanpa TOTP.
  await expect(page.locator("#kc-totp-settings-form, #kc-otp-login-form")).toHaveCount(0);
  await isiKodeWa(page);
  const lokasi = new URL((await tujuan).headers()["location"] ?? "");
  expect(lokasi.searchParams.get("state")).toBe(state);
  const kode = lokasi.searchParams.get("code") ?? "";
  expect(kode).not.toBe("");

  // Hanya satu penukaran: Keycloak membuang kode pada percobaan pertama dan mencabut sesi klien bila kode dipakai
  // ulang, jadi skenario negatif PKCE (verifier salah/hilang) tidak digabung di login yang dipakai test berikutnya.
  const r = await fetch(oidc("token"), {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "authorization_code",
      client_id: KLIEN,
      code: kode,
      redirect_uri: redirect,
      code_verifier: verifier,
    }),
  });
  expect(r.status, "penukaran kode dengan verifier PKCE").toBe(200);
  const j = (await r.json()) as { access_token: string; refresh_token: string };
  // Token untuk API pasien (audiens `rs-patient-api`) milik akun ini. Klaim `amr` tidak diperiksa di sini
  // (pemeriksaan backend: TD-454).
  const klaim = JSON.parse(Buffer.from(j.access_token.split(".")[1] ?? "", "base64url").toString("utf8")) as {
    aud?: string | string[];
    email?: string;
  };
  expect([klaim.aud ?? []].flat()).toContain("rs-patient-api");
  expect(klaim.email).toBe(akun.email);
  return { access: j.access_token, refresh: j.refresh_token };
}

test("Pasien daftar dengan nomor WhatsApp: worker menulis nomor belum terverifikasi, baris penyangga dihapus", async () => {
  test.setTimeout(180_000);
  pasien.nomorWa = nomorSintetis();
  const teks = await api("GET", "/patient/v1/consent-texts/current");
  expect(teks.status).toBe(200);
  const persetujuan = (JSON.parse(teks.teks) as {
    data: { consent_text_version_id: string; items: { consent_item_id: string; is_required: boolean }[] };
  }).data;
  const butir = persetujuan.items.filter((i) => i.is_required).map((i) => i.consent_item_id);
  const badan = {
    email: pasien.email,
    full_name: NAMA,
    birth_date: "1990-05-17",
    sex: "female",
    whatsapp_phone: bentukKetik(pasien.nomorWa),
    consent_text_version_id: persetujuan.consent_text_version_id,
    accepted_consent_item_ids: butir,
  };

  // NEGATIF (KEPUTUSAN-1354): tanpa nomor dan nomor tidak valid ditolak 422, tanpa akun.
  const tanpaNomor: Partial<typeof badan> = { ...badan };
  delete tanpaNomor.whatsapp_phone;
  expect((await api("POST", "/patient/v1/registrations", undefined, tanpaNomor)).status).toBe(422);
  const salah = await api("POST", "/patient/v1/registrations", undefined, { ...badan, whatsapp_phone: "+6581234567" });
  expect(salah.status).toBe(422);
  expect(salah.teks).toContain("whatsapp_phone");
  expect(salah.teks).not.toContain("6581234567");
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.account WHERE lower(email) = lower(:'email')", { email: pasien.email })).toBe("0");

  const r = await api("POST", "/patient/v1/registrations", undefined, badan);
  expect(r.status, r.teks).toBe(202);
  accountId = sql(
    E2E.dbSuperuser(),
    "SELECT id::text FROM app.account WHERE idp_realm = 'pasien' AND lower(email) = lower(:'email') AND deleted_at IS NULL",
    { email: pasien.email },
  );
  expect(accountId).toMatch(/^[0-9a-f-]{36}$/);

  // Worker IdP membuat pengguna: nomor dari penyangga menjadi `rs_wa_phone_pending` (belum terverifikasi), baris
  // penyangga dihapus sesudahnya (KEPUTUSAN-1353). Isi penyangga (hanya ciphertext Transit `vault:v<N>:`, terikat ke
  // ID niat) tidak diperiksa di sini: worker dapat menghapus baris sebelum test sempat membacanya. Itu diuji di test
  // Rust (`identity_registration.rs`, `identity_idp_openbao_policy.rs`) dan CHECK tabel (`db/test/tabel-app-a1.sql`).
  let atribut: Record<string, string[]> | null = null;
  for (let i = 0; i < 90 && atribut === null; i++) {
    atribut = await atributPengguna("pasien", pasien.email);
    if (atribut === null) await jeda(1_000);
  }
  expect(atribut, "pengguna Keycloak dibuat worker").not.toBeNull();
  expect(atribut?.["rs_wa_phone_pending"]).toEqual([pasien.nomorWa]);
  expect(atribut?.["rs_wa_phone"]).toBeUndefined();
  let sisa = "?";
  for (let i = 0; i < 30 && sisa !== "0"; i++) {
    sisa = sql(
      E2E.dbSuperuser(),
      `SELECT count(*) FROM app.idp_phone_pending b JOIN app.idp_provisioning_intent n ON n.id = b.intent_id
        WHERE n.account_id = :'akun'`,
      { akun: accountId },
    );
    if (sisa !== "0") await jeda(500);
  }
  expect(sisa, "baris penyangga dihapus sesudah pengguna dibuat").toBe("0");
});

test("Aktivasi: verifikasi email, atur password, kode WhatsApp ke nomor dari formulir daftar", async ({ page }) => {
  test.setTimeout(240_000);
  const nomor = pasien.nomorWa;
  await aktivasiDariEmail(page, pasien, new Set());
  // Nomor tidak diganti di langkah enrol: langkah `confirm` mengirim kode ke nomor formulir.
  expect(pasien.nomorWa).toBe(nomor);
  const atribut = await atributPengguna("pasien", pasien.email);
  expect(atribut?.["rs_wa_phone"]).toEqual([nomor]);
  expect(atribut?.["rs_wa_phone_pending"]).toBeUndefined();
});

test("Login PKCE dengan password dan kode WhatsApp, profil, logout, token ditolak", async ({ page }) => {
  test.setTimeout(240_000);
  token = await loginPkce(page, pasien);
  const t = token;

  // Akun diaktifkan dari event LOGIN pertama yang diambil worker (pengambil event, KEYCLOAK_EVENT_POLL_SECS=2).
  let profil = { status: 0, teks: "" };
  for (let i = 0; i < 60 && profil.status !== 200; i++) {
    profil = await api("GET", "/patient/v1/profile", t.access);
    if (profil.status !== 200) await jeda(1_000);
  }
  expect(profil.status, "profil sesudah login pertama").toBe(200);
  const data = (JSON.parse(profil.teks) as { data: { full_name: string; birth_date: string; confirmation_status: string } }).data;
  expect(data.full_name).toBe(NAMA);
  expect(data.birth_date).toBe("1990-05-17");
  expect(data.confirmation_status).toBe("unconfirmed");
  expect(sql(E2E.dbSuperuser(), "SELECT status FROM app.account WHERE id = :'akun'", { akun: accountId })).toBe("active");

  // Logout seperti aplikasi (end session dengan refresh token).
  const keluar = await fetch(oidc("logout"), {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ client_id: KLIEN, refresh_token: t.refresh }),
  });
  expect(keluar.status).toBe(204);

  // NEGATIF: refresh token sesi yang sudah keluar ditolak Keycloak.
  const segarkan = await fetch(oidc("token"), {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ grant_type: "refresh_token", client_id: KLIEN, refresh_token: t.refresh }),
  });
  expect(segarkan.status).toBe(400);

  // NEGATIF: access token lama (belum kedaluwarsa) ditolak backend sesudah event LOGOUT diambil (pencabutan sesi).
  let lama = 200;
  for (let i = 0; i < 60 && lama !== 401; i++) {
    lama = (await api("GET", "/patient/v1/profile", t.access)).status;
    if (lama !== 401) await jeda(1_000);
  }
  expect(lama, "token lama ditolak sesudah logout").toBe(401);
});

test("Audit pasien: E-04 daftar, E-01 login, E-03 logout; tanpa nomor, password, kode, atau token (ADR-005)", async () => {
  test.setTimeout(180_000);
  let sisa = "?";
  for (let i = 0; i < 120 && sisa !== "0"; i++) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa !== "0") await jeda(1_000);
  }
  expect(sisa).toBe("0");
  const hitung = (kode: string, aksi: string): number =>
    Number(
      sql(
        E2E.dbAudit(),
        `SELECT count(*) FROM audit.audit_event
          WHERE event_code = :'kode' AND action_name = :'aksi' AND outcome = 'success' AND object_id = :'akun'`,
        { kode, aksi, akun: accountId },
      ),
    );
  expect(hitung("e_04", "account_registered")).toBe(1);
  expect(hitung("e_01", "login")).toBeGreaterThanOrEqual(1);
  expect(hitung("e_03", "logout")).toBeGreaterThanOrEqual(1);

  const nomor = pasien.nomorWa ?? "";
  expect(nomor).toMatch(/^\+62812\d{8}$/);
  const rahasia = [
    pasien.password,
    ...pasien.kodePemulihan,
    E2E.kodeWa(),
    nomor,
    nomor.slice(1),
    `0${nomor.slice(3)}`,
    nomor.slice(3),
    bentukKetik(nomor),
    token?.access ?? "",
    token?.refresh ?? "",
  ];
  const isiAudit = sql(
    E2E.dbAudit(),
    "SELECT coalesce(string_agg(row_to_json(e)::text, E'\\n'), '') FROM audit.audit_event e",
  );
  expect(isiAudit.length).toBeGreaterThan(0);
  for (const [i, s] of rahasia.entries()) {
    expect(s.length, `nilai rahasia ke-${String(i)} terlalu pendek untuk dicari`).toBeGreaterThanOrEqual(6);
    expect(isiAudit.includes(s), `nilai rahasia ke-${String(i)} muncul di audit`).toBe(false);
  }
});
