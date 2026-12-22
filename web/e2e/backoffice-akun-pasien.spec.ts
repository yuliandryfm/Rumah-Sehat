// US-207 AC1, AC4 (KU-10; ADR-030, usulan amandemen 2026-12-14): Layanan Pelanggan mencari akun pasien dengan email
// lengkap di layar Akun pasien dan menonaktifkannya dengan alasan. Token pasien yang masih terbuka langsung ditolak
// `401` `2004`; worker IdP mencabut setiap sesi (session_revocation alasan `account_deactivated`), menonaktifkan pengguna
// Keycloak, dan mengakhiri sesinya (refresh token ditolak, login baru gagal). Super Admin lalu mengaktifkan kembali
// dengan alasan (dialog memperingatkan verifikasi identitas lebih dulu): worker IdP mencabut sisa sesi lalu mengaktifkan
// pengguna Keycloak, pasien dapat login lagi, sedangkan token akses yang dicetak tepat sebelum penonaktifan dan belum
// kedaluwarsa tetap ditolak (pencabutan sungguhan, bukan kedaluwarsa; review keamanan US-207 catatan 13). Negatif:
// Verifikator ditolak `403` `2003`; nonaktifkan akun yang sudah nonaktif `409` `3005` (aktifkan kembali saat penonaktifan
// masih diproses atau sesudah penonaktifan gagal diuji di `apps/rs-backend/tests/identity_patient_accounts_http.rs`).
//
// Pasien diperankan test seperti `pasien-wa.spec.ts` (daftar lewat API, aktivasi email, login PKCE di halaman Keycloak).
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-akun-pasien.spec.ts` (stack sekali pakai;
// KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Cuplikan desktop 1440 dan ponsel 390 hanya bila
// E2E_CUPLIKAN_US207 diisi.
//
// US-207 AC5 (AP-4; KEPUTUSAN-665, ADR-030 usulan amandemen 2026-12-14b): Super Admin tidak ditawari dan API menolaknya
// `403`; Layanan Pelanggan memulai atur ulang verifikasi WhatsApp dengan alasan, kartu menampilkan "Menunggu konfirmasi
// pasien" dan belum ada niat IdP (nomor lama tetap berlaku sampai tautan email dibuka). Penukaran tautan, worker, dan
// negatifnya diuji di `apps/rs-backend/tests/identity_patient_factor_reset.rs`. Cuplikan hanya bila
// E2E_CUPLIKAN_US207_AC5 diisi.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { jeda, masuk } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { KLIEN_PASIEN, apiPasien, loginPkce, oidcPasien, pasienAktif, type PasienAktif, type Token } from "./lib/pasien.ts";

test.describe.configure({ mode: "serial" });

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const NAMA = "Dewi Pasien Sintetis";
const konteks: BrowserContext[] = [];
let layanan: Page;
let superAdmin: Page;
let verifikator: Page;
let pasien: PasienAktif;
let halamanPasien: Page;
/** Token pasien yang dicetak tepat sebelum penonaktifan (AP-2), dipakai lagi di AP-3 selagi belum kedaluwarsa. */
let tokenSegar: Token;

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

async function foto(p: Page, nama: string, variabel = "E2E_CUPLIKAN_US207"): Promise<void> {
  const dir = process.env[variabel];
  if (dir === undefined || dir === "") return;
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' }).catch(() => undefined);
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await jeda(500);
    await p.screenshot({ path: `${dir}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

const q = (teks: string, nilai: Record<string, string>): string => sql(E2E.dbSuperuser(), teks, nilai);

async function tunggu(cek: () => Promise<boolean> | boolean, pesan: string, batasMs = 90_000): Promise<void> {
  const akhir = Date.now() + batasMs;
  while (Date.now() < akhir) {
    if (await cek()) return;
    await jeda(1_000);
  }
  throw new Error(pesan);
}

/** Status niat terakhir operasi `operasi` untuk akun pasien. */
function statusNiat(operasi: string): string {
  return q(
    "SELECT s.status FROM app.idp_provisioning_intent i JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id " +
      "WHERE i.account_id = :'id'::uuid AND i.operation = :'op' ORDER BY i.created_at DESC LIMIT 1",
    { id: pasien.accountId, op: operasi },
  );
}

async function segarkan(refresh: string): Promise<number> {
  const r = await fetch(oidcPasien("token"), {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ grant_type: "refresh_token", client_id: KLIEN_PASIEN, refresh_token: refresh }),
  });
  return r.status;
}

/** Token baru lewat refresh token (sesi SSO masih hidup, jadi login PKCE ulang tidak menampilkan formulir). */
async function cetakToken(refresh: string): Promise<Token> {
  const r = await fetch(oidcPasien("token"), {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ grant_type: "refresh_token", client_id: KLIEN_PASIEN, refresh_token: refresh }),
  });
  expect(r.status, "refresh token sebelum penonaktifan").toBe(200);
  const j = (await r.json()) as { access_token: string; refresh_token: string };
  return { access: j.access_token, refresh: j.refresh_token };
}

/** Detik tersisa sampai klaim `exp` token akses. */
function sisaDetik(akses: string): number {
  const klaim = JSON.parse(Buffer.from(akses.split(".")[1] ?? "", "base64url").toString("utf8")) as { exp?: number };
  return (klaim.exp ?? 0) - Math.floor(Date.now() / 1000);
}

async function cariPasien(p: Page): Promise<void> {
  await p.getByLabel(/Email akun pasien/).fill(pasien.akun.email.toUpperCase());
  await p.getByRole("button", { name: "Cari" }).click();
  await expect(p.getByRole("article", { name: `Akun ${NAMA}` })).toBeVisible();
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(360_000);
  halamanPasien = await konteksBaru(browser);
  pasien = await pasienAktif(halamanPasien, "pasien-us207", NAMA);
  const ls = await buatAdmin("layanan-us207", ["customer_service"]);
  layanan = await konteksBaru(browser);
  await masuk(layanan, E2E.backoffice(), ls.akun);
  const sa = await buatAdmin("super-us207", ["super_admin"]);
  superAdmin = await konteksBaru(browser);
  await masuk(superAdmin, E2E.backoffice(), sa.akun);
  const vf = await buatAdmin("verifikator-us207", ["verifier"]);
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), vf.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("AP-1: Verifikator tidak punya menu Akun pasien dan API menolaknya 403", async () => {
  // CR-063 (TD-1043): menu Akun pasien milik Aplikasi Pasien.
  await verifikator.goto(`${E2E.backoffice()}/aplikasi/pasien`);
  await expect(verifikator.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(verifikator.getByRole("navigation").getByRole("link", { name: "Akun pasien" })).toHaveCount(0);
  const r = await bff(verifikator, "POST", "/backoffice/v1/patient-account-searches", { email: pasien.akun.email });
  expect(r.status).toBe(403);
  expect(rc(r.teks)).toBe(RC.tidakDiizinkan);
  const d = await bff(verifikator, "POST", `/backoffice/v1/patient-accounts/${pasien.accountId}/deactivate`, { reason: "Tidak boleh" });
  expect(d.status).toBe(403);
  expect(q("SELECT status FROM app.account WHERE id = :'id'::uuid", { id: pasien.accountId })).toBe("active");
});

test("AP-2: Layanan Pelanggan menonaktifkan akun pasien; token terbuka langsung ditolak, login dan refresh ditutup worker", async () => {
  test.setTimeout(180_000);
  await layanan.goto(`${E2E.backoffice()}/aplikasi/pasien`);
  await layanan.getByRole("navigation").getByRole("link", { name: "Akun pasien" }).click();
  await expect(layanan.getByRole("heading", { level: 1, name: "Akun pasien" })).toBeVisible();
  await foto(layanan, "30-akun-pasien-awal");
  // Email sebagian bukan pencarian.
  await layanan.getByLabel(/Email akun pasien/).fill(pasien.akun.email.split("@")[0] ?? "");
  await layanan.getByRole("button", { name: "Cari" }).click();
  await expect(layanan.getByText(/email akun pasien secara lengkap/)).toBeVisible();
  await cariPasien(layanan);
  const kartu = layanan.getByRole("article", { name: `Akun ${NAMA}` });
  await expect(kartu.getByText("Aktif", { exact: true })).toBeVisible();
  await foto(layanan, "31-hasil-aktif");

  await kartu.getByRole("button", { name: "Nonaktifkan akun" }).click();
  const dialog = layanan.getByRole("alertdialog", { name: `Nonaktifkan akun ${NAMA}?` });
  await dialog.getByRole("button", { name: "Nonaktifkan akun" }).click();
  await expect(dialog.getByText(/Alasan wajib diisi/)).toBeVisible();
  await dialog.getByLabel("Alasan (wajib)").fill("Laporan penyalahgunaan akun dari pemilik akun (uji sintetis)");
  await expect(dialog.getByText(/Tulis tanpa data pribadi/)).toBeVisible();
  await foto(layanan, "32-dialog-nonaktifkan");
  // Token dicetak tepat sebelum penonaktifan: penolakannya nanti membuktikan pencabutan, bukan kedaluwarsa.
  tokenSegar = await cetakToken(pasien.token.refresh);
  const sebelum = await apiPasien("GET", "/patient/v1/profile", tokenSegar.access);
  expect(sebelum.status, sebelum.teks).toBe(200);
  await dialog.getByRole("button", { name: "Nonaktifkan akun" }).click();
  await expect(layanan.getByText(/dinonaktifkan. Pasien langsung keluar/)).toBeVisible();
  await expect(kartu.getByText("Nonaktif", { exact: true })).toBeVisible();
  await expect(kartu.getByText("Laporan penyalahgunaan akun dari pemilik akun (uji sintetis)")).toBeVisible();
  await foto(layanan, "33-hasil-nonaktif");

  // KU-10 butir b: permintaan berikutnya dengan token terbuka ditolak seketika.
  const profil = await apiPasien("GET", "/patient/v1/profile", tokenSegar.access);
  expect(profil.status).toBe(401);
  expect(rc(profil.teks)).toBe(RC.akunNonaktif);

  // Worker IdP: sesi dicabut di session_revocation, pengguna Keycloak dinonaktifkan dan sesinya diakhiri.
  await tunggu(() => statusNiat("disable_user") === "succeeded", "niat disable_user tidak selesai");
  expect(
    Number(q("SELECT count(*) FROM app.session_revocation WHERE account_id = :'id'::uuid AND reason_code = 'account_deactivated'", { id: pasien.accountId })),
  ).toBeGreaterThan(0);
  expect(await segarkan(tokenSegar.refresh)).toBe(400);

  // Nonaktifkan lagi akun yang sudah nonaktif: 409 3005.
  const ulang = await bff(layanan, "POST", `/backoffice/v1/patient-accounts/${pasien.accountId}/deactivate`, { reason: "Ulang" });
  expect(ulang.status).toBe(409);
  expect(rc(ulang.teks)).toBe(RC.konflikStatus);
});

test("AP-3: Super Admin mengaktifkan kembali; pasien dapat login lagi, token akses lama tetap ditolak", async () => {
  test.setTimeout(180_000);
  await superAdmin.goto(`${E2E.backoffice()}/akun-pasien`);
  await cariPasien(superAdmin);
  const kartu = superAdmin.getByRole("article", { name: `Akun ${NAMA}` });
  await kartu.getByRole("button", { name: "Aktifkan kembali" }).click();
  const dialog = superAdmin.getByRole("alertdialog", { name: `Aktifkan kembali akun ${NAMA}?` });
  await expect(dialog.getByText("Verifikasi identitas pemilik akun lebih dulu")).toBeVisible();
  await dialog.getByLabel("Alasan (wajib)").fill("Identitas pemilik akun sudah dikonfirmasi (uji sintetis)");
  await foto(superAdmin, "34-dialog-aktifkan");
  await dialog.getByRole("button", { name: "Aktifkan kembali" }).click();
  await expect(superAdmin.getByText(/aktif kembali. Pasien dapat masuk lagi/)).toBeVisible();
  await expect(kartu.getByText("Aktif", { exact: true })).toBeVisible();
  await foto(superAdmin, "35-hasil-aktif-kembali");

  await tunggu(() => statusNiat("enable_user") === "succeeded", "niat enable_user tidak selesai");
  // Token akses yang dicetak sebelum penonaktifan belum kedaluwarsa, akun sudah aktif lagi, tetapi tetap ditolak:
  // sesinya dicabut (session_revocation `account_deactivated`).
  expect(sisaDetik(tokenSegar.access), "token segar masih berlaku saat diperiksa").toBeGreaterThan(5);
  const lama = await apiPasien("GET", "/patient/v1/profile", tokenSegar.access);
  expect(lama.status).toBe(401);
  expect(rc(lama.teks)).toBe(RC.belumLogin);
  const baru = await loginPkce(halamanPasien, pasien.akun);
  const profil = await apiPasien("GET", "/patient/v1/profile", baru.access);
  expect(profil.status, profil.teks).toBe(200);

  // Audit E-10 kedua aksi (sesudah relay ke database audit) tanpa alasan atau email.
  await tunggu(() => sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox") === "0", "outbox audit tidak terkuras", 30_000);
  const id = { id: pasien.accountId };
  const aksi = sql(
    E2E.dbAudit(),
    "SELECT string_agg(action_name, ',' ORDER BY occurred_at) FROM audit.audit_event WHERE object_id = :'id' AND event_code = 'e_10'",
    id,
  );
  expect(aksi).toContain("patient_account_deactivated");
  expect(aksi).toContain("patient_account_reactivated");
  expect(aksi).toContain("idp_user_disabled");
  expect(aksi).toContain("idp_user_enabled");
  const isi = sql(
    E2E.dbAudit(),
    "SELECT coalesce(string_agg((to_jsonb(e) - 'prev_hash' - 'event_hash')::text, E'\\n'), '') FROM audit.audit_event e WHERE object_id = :'id'",
    id,
  );
  expect(isi.includes(pasien.akun.email)).toBe(false);
  expect(isi.includes("penyalahgunaan")).toBe(false);
  expect(isi.includes("dikonfirmasi")).toBe(false);
});

test("AP-4: hanya Layanan Pelanggan memulai atur ulang verifikasi WhatsApp; belum ada perubahan sampai tautan dibuka", async () => {
  test.setTimeout(120_000);
  const cuplikan = "E2E_CUPLIKAN_US207_AC5";
  // Super Admin: tanpa tombol, dan API menolak 403 2003 tanpa baris permintaan.
  await superAdmin.goto(`${E2E.backoffice()}/akun-pasien`);
  await cariPasien(superAdmin);
  const kartuSa = superAdmin.getByRole("article", { name: `Akun ${NAMA}` });
  await expect(kartuSa.getByRole("heading", { name: "Verifikasi WhatsApp" })).toBeVisible();
  await expect(kartuSa.getByRole("button", { name: "Atur ulang verifikasi WhatsApp" })).toHaveCount(0);
  const ditolak = await bff(superAdmin, "POST", `/backoffice/v1/patient-accounts/${pasien.accountId}/factor-resets`, {
    reason: "Tidak boleh",
  });
  expect(ditolak.status).toBe(403);
  expect(rc(ditolak.teks)).toBe(RC.tidakDiizinkan);
  const jumlah = () => q("SELECT count(*) FROM app.patient_factor_reset_request WHERE account_id = :'id'::uuid", { id: pasien.accountId });
  expect(jumlah()).toBe("0");

  await layanan.goto(`${E2E.backoffice()}/akun-pasien`);
  await cariPasien(layanan);
  const kartu = layanan.getByRole("article", { name: `Akun ${NAMA}` });
  await expect(kartu.getByText(/Belum pernah diatur ulang/)).toBeVisible();
  await foto(layanan, "40-kartu-verifikasi-wa", cuplikan);
  await kartu.getByRole("button", { name: "Atur ulang verifikasi WhatsApp" }).click();
  const dialog = layanan.getByRole("alertdialog", { name: `Atur ulang verifikasi WhatsApp ${NAMA}?` });
  await expect(dialog.getByText(pasien.akun.email)).toBeVisible();
  await expect(dialog.getByText("Jangan minta kode atau password")).toBeVisible();
  await dialog.getByRole("button", { name: "Kirim tautan konfirmasi" }).click();
  await expect(dialog.getByText(/Alasan wajib diisi/)).toBeVisible();
  await foto(layanan, "41-dialog-alasan-wajib", cuplikan);
  await dialog.getByLabel("Alasan (wajib)").fill("Ponsel hilang dan kode pemulihan tidak tersimpan, laporan telepon (uji sintetis)");
  await foto(layanan, "42-dialog-atur-ulang", cuplikan);
  await dialog.getByRole("button", { name: "Kirim tautan konfirmasi" }).click();
  await expect(layanan.getByText(/Tautan konfirmasi dikirim ke/)).toBeVisible();
  await expect(kartu.getByText("Menunggu konfirmasi pasien")).toBeVisible();
  await expect(kartu.getByRole("button", { name: "Kirim tautan baru" })).toBeVisible();
  await foto(layanan, "43-menunggu-konfirmasi", cuplikan);

  expect(jumlah()).toBe("1");
  // Belum ada niat IdP: nomor WhatsApp lama tetap berlaku sampai pasien membuka tautan di email akun.
  expect(
    q("SELECT count(*) FROM app.idp_provisioning_intent WHERE account_id = :'id'::uuid AND purpose = 'patient_factor_reset'", {
      id: pasien.accountId,
    }),
  ).toBe("0");
});
