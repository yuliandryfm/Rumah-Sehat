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

import { expect, test } from "@playwright/test";
import { aktivasiDariEmail, jeda } from "./lib/alur.ts";
import { atributPengguna, emailAcak, passwordAcak, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, nomorSintetis, type Akun } from "./lib/mfa.ts";
import {
  KLIEN_PASIEN as KLIEN,
  apiPasien as api,
  badanPendaftaran,
  bentukKetik,
  idAkunPasien,
  loginPkce,
  oidcPasien as oidc,
  tungguPenggunaPasien,
  tungguProfil,
  type Token,
} from "./lib/pasien.ts";

test.describe.configure({ mode: "serial" });

const NAMA = "Siti Pasien Sintetis";

const pasien: Akun = akunBaru(emailAcak("pasien-wa"), passwordAcak());
let accountId = "";
let token: Token | null = null;

test("Pasien daftar dengan nomor WhatsApp: worker menulis nomor belum terverifikasi, baris penyangga dihapus", async () => {
  test.setTimeout(180_000);
  pasien.nomorWa = nomorSintetis();
  const badan = await badanPendaftaran(pasien, NAMA);

  // NEGATIF (KEPUTUSAN-1354): tanpa nomor dan nomor tidak valid ditolak 422, tanpa akun.
  const tanpaNomor: Record<string, unknown> = { ...badan };
  delete tanpaNomor["whatsapp_phone"];
  expect((await api("POST", "/patient/v1/registrations", undefined, tanpaNomor)).status).toBe(422);
  const salah = await api("POST", "/patient/v1/registrations", undefined, { ...badan, whatsapp_phone: "+6581234567" });
  expect(salah.status).toBe(422);
  expect(salah.teks).toContain("whatsapp_phone");
  expect(salah.teks).not.toContain("6581234567");
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.account WHERE lower(email) = lower(:'email')", { email: pasien.email })).toBe("0");

  const r = await api("POST", "/patient/v1/registrations", undefined, badan);
  expect(r.status, r.teks).toBe(202);
  accountId = idAkunPasien(pasien.email);
  expect(accountId).toMatch(/^[0-9a-f-]{36}$/);

  // Worker IdP membuat pengguna: nomor dari penyangga menjadi `rs_wa_phone_pending` (belum terverifikasi), baris
  // penyangga dihapus sesudahnya (KEPUTUSAN-1353). Isi penyangga (hanya ciphertext Transit `vault:v<N>:`, terikat ke
  // ID niat) tidak diperiksa di sini: worker dapat menghapus baris sebelum test sempat membacanya. Itu diuji di test
  // Rust (`identity_registration.rs`, `identity_idp_openbao_policy.rs`) dan CHECK tabel (`db/test/tabel-app-a1.sql`).
  const atribut = await tungguPenggunaPasien(pasien.email);
  expect(atribut["rs_wa_phone_pending"]).toEqual([pasien.nomorWa]);
  expect(atribut["rs_wa_phone"]).toBeUndefined();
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
  const profil = await tungguProfil(t.access);
  const data = (JSON.parse(profil.teks) as { data: { full_name: string; birth_date: string; confirmation_status: string } }).data;
  expect(data.full_name).toBe(NAMA);
  expect(data.birth_date).toBe("1990-05-17");
  expect(data.confirmation_status).toBe("unconfirmed");
  expect(sql(E2E.dbSuperuser(), "SELECT status FROM app.account WHERE id = :'akun'", { akun: accountId })).toBe("active");

  // KEPUTUSAN-752 satu nomor (TD-460): event pengikatan nomor dari Keycloak sungguhan → niat `sync_wa_phone` → worker
  // IdP menyalin `rs_wa_phone` terverifikasi menjadi nomor HP profil.
  let nomorProfil: unknown = null;
  for (let i = 0; i < 60 && nomorProfil !== pasien.nomorWa; i++) {
    const r = await api("GET", "/patient/v1/profile", t.access);
    nomorProfil = (JSON.parse(r.teks) as { data: { phone: string | null } }).data.phone;
    if (nomorProfil !== pasien.nomorWa) await jeda(1_000);
  }
  expect(nomorProfil, "nomor HP profil = nomor WhatsApp terverifikasi").toBe(pasien.nomorWa);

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
