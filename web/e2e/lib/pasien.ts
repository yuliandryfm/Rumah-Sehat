// Pasien untuk E2E (KHUSUS E2E): aplikasi pasien adalah aplikasi mobile di repositori terpisah (CR-019), jadi "aplikasi"
// diperankan test lewat API pasien (kontrak `openapi/pasien.json`) dan halaman Keycloak realm `pasien` dengan klien publik
// `rs-pasien-mobile` (Authorization Code + PKCE S256). Dipakai bersama pasien-wa.spec.ts (yang menguji langkahnya satu
// per satu) dan spec Back Office yang butuh data dari pasien (keluhan, pengajuan identitas). Password, nomor, NIK, dan
// token hanya di memori.

import { createHash, randomBytes, randomInt } from "node:crypto";
import { expect, type Page } from "@playwright/test";
import { aktivasiDariEmail, isiLoginKeycloak, jeda } from "./alur.ts";
import { atributPengguna, emailAcak, passwordAcak, sql } from "./fixture.ts";
import { E2E } from "./lingkungan.ts";
import { akunBaru, isiKodeWa, nomorSintetis, type Akun } from "./mfa.ts";

export const KLIEN_PASIEN = "rs-pasien-mobile";

export interface Token {
  readonly access: string;
  readonly refresh: string;
}

export const oidcPasien = (jalur: string): string => `${E2E.keycloak()}/realms/pasien/protocol/openid-connect/${jalur}`;
const b64url = (b: Buffer): string => b.toString("base64url");

/** Bentuk ketik pengguna dari nomor bentuk simpan +62812xxxxxxxx: `0812-xxxx-xxxx`. */
export function bentukKetik(simpan: string): string {
  const lokal = `0${simpan.slice(3)}`;
  return `${lokal.slice(0, 4)}-${lokal.slice(4, 8)}-${lokal.slice(8)}`;
}

/** Panggilan API pasien seperti aplikasi (bearer token opsional, badan JSON opsional). */
export async function apiPasien(
  metode: "GET" | "POST" | "PUT",
  jalur: string,
  akses?: string,
  body?: unknown,
): Promise<{ status: number; teks: string }> {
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
export async function loginPkce(page: Page, akun: Akun): Promise<Token> {
  const verifier = b64url(randomBytes(48));
  const challenge = b64url(createHash("sha256").update(verifier).digest());
  const state = b64url(randomBytes(16));
  const redirect = E2E.pasienRedirect();
  const q = new URLSearchParams({
    client_id: KLIEN_PASIEN,
    response_type: "code",
    redirect_uri: redirect,
    scope: "openid",
    code_challenge: challenge,
    code_challenge_method: "S256",
    state,
  });
  // Redirect terakhir menuju skema aplikasi; peramban tidak dapat membukanya, jadi header Location yang dibaca.
  const tujuan = page.waitForResponse((r) => (r.headers()["location"] ?? "").startsWith(redirect), { timeout: 60_000 });
  await page.goto(`${oidcPasien("auth")}?${q.toString()}`);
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
  const r = await fetch(oidcPasien("token"), {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "authorization_code",
      client_id: KLIEN_PASIEN,
      code: kode,
      redirect_uri: redirect,
      code_verifier: verifier,
    }),
  });
  expect(r.status, "penukaran kode dengan verifier PKCE").toBe(200);
  const j = (await r.json()) as { access_token: string; refresh_token: string };
  // Token untuk API pasien (audiens `rs-patient-api`) milik akun ini. Klaim `amr` tidak diperiksa di sini, tetapi
  // backend menolak token pasien tanpa `pwd` + `wa_otp`/`rcode` di `amr` (TD-454), jadi panggilan API berikutnya
  // dengan token ini sekaligus membuktikan `amr` token Keycloak sungguhan.
  const klaim = JSON.parse(Buffer.from(j.access_token.split(".")[1] ?? "", "base64url").toString("utf8")) as {
    aud?: string | string[];
    email?: string;
  };
  expect([klaim.aud ?? []].flat()).toContain("rs-patient-api");
  expect(klaim.email).toBe(akun.email);
  return { access: j.access_token, refresh: j.refresh_token };
}

/** Badan pendaftaran pasien dengan teks persetujuan berlaku dan semua butir wajib dicentang. */
export async function badanPendaftaran(akun: Akun, nama: string): Promise<Record<string, unknown>> {
  const teks = await apiPasien("GET", "/patient/v1/consent-texts/current");
  expect(teks.status).toBe(200);
  const persetujuan = (JSON.parse(teks.teks) as {
    data: { consent_text_version_id: string; items: { consent_item_id: string; is_required: boolean }[] };
  }).data;
  return {
    email: akun.email,
    full_name: nama,
    birth_date: "1990-05-17",
    sex: "female",
    whatsapp_phone: bentukKetik(akun.nomorWa ?? ""),
    consent_text_version_id: persetujuan.consent_text_version_id,
    accepted_consent_item_ids: persetujuan.items.filter((i) => i.is_required).map((i) => i.consent_item_id),
  };
}

/** ID akun aplikasi pasien `email` (realm `pasien`, belum dihapus). */
export function idAkunPasien(email: string): string {
  return sql(
    E2E.dbSuperuser(),
    "SELECT id::text FROM app.account WHERE idp_realm = 'pasien' AND lower(email) = lower(:'email') AND deleted_at IS NULL",
    { email },
  );
}

/** Menunggu worker IdP membuat pengguna Keycloak realm `pasien`; mengembalikan atributnya. */
export async function tungguPenggunaPasien(email: string): Promise<Record<string, string[]>> {
  let atribut: Record<string, string[]> | null = null;
  for (let i = 0; i < 90 && atribut === null; i++) {
    atribut = await atributPengguna("pasien", email);
    if (atribut === null) await jeda(1_000);
  }
  expect(atribut, "pengguna Keycloak dibuat worker").not.toBeNull();
  return atribut ?? {};
}

/** Menunggu profil pasien terbaca (akun diaktifkan dari event LOGIN pertama yang diambil worker). */
export async function tungguProfil(akses: string): Promise<{ status: number; teks: string }> {
  let profil = { status: 0, teks: "" };
  for (let i = 0; i < 60 && profil.status !== 200; i++) {
    profil = await apiPasien("GET", "/patient/v1/profile", akses);
    if (profil.status !== 200) await jeda(1_000);
  }
  expect(profil.status, "profil sesudah login pertama").toBe(200);
  return profil;
}

export interface PasienAktif {
  readonly akun: Akun;
  readonly accountId: string;
  readonly token: Token;
}

/**
 * Pasien siap pakai lewat alur penuh yang sama dengan aplikasi: daftar dengan nomor WhatsApp, worker membuat pengguna,
 * aktivasi dari email (verifikasi email, password, kode WhatsApp), login PKCE, profil terbaca.
 */
export async function pasienAktif(page: Page, awalan: string, nama: string): Promise<PasienAktif> {
  const akun = akunBaru(emailAcak(awalan), passwordAcak());
  akun.nomorWa = nomorSintetis();
  const r = await apiPasien("POST", "/patient/v1/registrations", undefined, await badanPendaftaran(akun, nama));
  expect(r.status, r.teks).toBe(202);
  const accountId = idAkunPasien(akun.email);
  expect(accountId).toMatch(/^[0-9a-f-]{36}$/);
  await tungguPenggunaPasien(akun.email);
  await aktivasiDariEmail(page, akun, new Set());
  const token = await loginPkce(page, akun);
  await tungguProfil(token.access);
  return { akun, accountId, token };
}

/** NIK sintetis 16 digit berawalan 99 (sama dengan `synthetic_nik` test Rust); hanya di memori proses test. */
export function nikSintetis(): string {
  let s = "99";
  for (let i = 0; i < 14; i++) s += String(randomInt(10));
  return s;
}

/** ID penerima layanan pemilik akun dari profil; data diri dikonfirmasi lebih dulu bila belum (US-101 AC1d). */
export async function penerimaPemilik(akses: string, nama: string): Promise<string> {
  const p = JSON.parse((await apiPasien("GET", "/patient/v1/profile", akses)).teks) as {
    data: { care_recipient_id: string; confirmation_status: string };
  };
  if (p.data.confirmation_status !== "confirmed") {
    const r = await apiPasien("POST", "/patient/v1/profile/confirmation", akses, { full_name: nama, birth_date: "1990-05-17", sex: "female" });
    expect(r.status, r.teks).toBe(200);
  }
  return p.data.care_recipient_id;
}

/**
 * Pengajuan NIK dan foto KTP seperti aplikasi (US-106): slot unggah, unggah langsung ke object storage (PUT dengan
 * header persis atau POST multipart dengan field), lalu `identity-submissions`. Mengembalikan ID permintaan verifikasi.
 */
export async function ajukanIdentitas(akses: string, idPenerima: string, nik: string, foto: Buffer): Promise<string> {
  const r = await apiPasien("POST", `/patient/v1/care-recipients/${idPenerima}/identity-submissions`, akses, {
    nik,
    upload_slot_id: await unggahFotoIdentitas(akses, foto),
  });
  expect(r.status, r.teks).toBe(201);
  const d = (JSON.parse(r.teks) as { data: { identity_verification_request_id: string; status: string } }).data;
  expect(d.status).toBe("pending");
  return d.identity_verification_request_id;
}

/**
 * Anggota keluarga ditambahkan seperti aplikasi (US-108): persyaratan untuk tanggal lahir (dewasa = KTP, anak = KK
 * beserta teks persetujuan orang tua/wali), unggah foto dokumen, semua butir persetujuan wajib dipilih. Mengembalikan
 * ID penerima layanan anggota keluarga; pengajuan verifikasinya langsung Menunggu verifikasi.
 */
export async function tambahAnggotaKeluarga(
  akses: string,
  anggota: { nama: string; hubungan: "child" | "spouse" | "parent" | "other"; tanggalLahir: string; nik: string; foto: Buffer },
): Promise<string> {
  const q = await apiPasien("GET", `/patient/v1/family-member-requirements?birth_date=${anggota.tanggalLahir}`, akses);
  expect(q.status, q.teks).toBe(200);
  const syarat = (JSON.parse(q.teks) as {
    data: { consent: { consent_text_version_id: string; items: { consent_item_id: string; is_required: boolean }[] } };
  }).data;
  const r = await apiPasien("POST", "/patient/v1/family-members", akses, {
    full_name: anggota.nama,
    relationship: anggota.hubungan,
    birth_date: anggota.tanggalLahir,
    sex: "male",
    nik: anggota.nik,
    upload_slot_id: await unggahFotoIdentitas(akses, anggota.foto),
    consent_text_version_id: syarat.consent.consent_text_version_id,
    accepted_consent_item_ids: syarat.consent.items.map((i) => i.consent_item_id),
  });
  expect(r.status, r.teks).toBe(201);
  return (JSON.parse(r.teks) as { data: { care_recipient_id: string } }).data.care_recipient_id;
}

/** Slot unggah foto dokumen identitas (KTP atau KK) lalu unggah langsung ke object storage; mengembalikan ID slot. */
async function unggahFotoIdentitas(akses: string, foto: Buffer): Promise<string> {
  const s = await apiPasien("POST", "/patient/v1/ktp-photos/upload-slots", akses, { content_type: "image/png", size_bytes: foto.length });
  expect(s.status, s.teks).toBe(201);
  const slot = (JSON.parse(s.teks) as {
    data: {
      upload_slot_id: string;
      method: "put" | "post";
      url: string;
      fields: { name: string; value: string }[];
      headers: { name: string; value: string }[];
    };
  }).data;
  let unggah: Response;
  if (slot.method === "put") {
    unggah = await fetch(slot.url, {
      method: "PUT",
      headers: Object.fromEntries(slot.headers.map((h) => [h.name, h.value])),
      body: new Uint8Array(foto),
    });
  } else {
    const f = new FormData();
    for (const x of slot.fields) f.append(x.name, x.value);
    f.append("file", new Blob([new Uint8Array(foto)], { type: "image/png" }), "ktp.png");
    unggah = await fetch(slot.url, { method: "POST", body: f });
  }
  expect(unggah.ok, `unggah foto dokumen identitas (HTTP ${String(unggah.status)})`).toBe(true);
  return slot.upload_slot_id;
}

export interface StatusIdentitas {
  readonly status: string;
  readonly rejection_reason?: string | null;
  readonly rejection_note?: string | null;
  readonly can_submit: boolean;
}

/** Status identitas penerima layanan dilihat pasien (alasan penolakan tampil ke pasien, US-201 AC3). */
export async function statusIdentitas(akses: string, idPenerima: string): Promise<StatusIdentitas> {
  const r = await apiPasien("GET", `/patient/v1/care-recipients/${idPenerima}/identity`, akses);
  expect(r.status, r.teks).toBe(200);
  return (JSON.parse(r.teks) as { data: StatusIdentitas }).data;
}
