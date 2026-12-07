// Langkah pemulihan akses HR di peramban (KHUSUS E2E, A32-T15 P10): formulir publik `/bantuan-akses`, antrean dan
// detail backoffice `/pemulihan-akses`, dan jawaban rekan di member area `/kelola-hr/pemulihan-akses`. Selektor
// mengikuti teks dan peran ARIA layar (rancangan A32-T15 §3.1, §3.3, §3.4; DG v1.5 K02/C15). Faktor kedua tetap hanya
// lewat lib/mfa.ts (TD-189).

import { expect, type Locator, type Page, type Response } from "@playwright/test";
import { E2E } from "./lingkungan.ts";
import { masukUlang, type Akun } from "./mfa.ts";

export const JALUR_PUBLIK_AJUKAN = "/v1/public/corporate-access-recovery-requests";
export const JALUR_PUBLIK_BATAL = "/v1/public/corporate-access-recovery-cancellations";
export const JALUR_REKAN = "/kelola-hr/pemulihan-akses";

/** Isian formulir publik pemulihan akses (data sintetis). */
export interface IsianPemulihan {
  readonly email: string;
  readonly nama: string;
  readonly keterangan: string;
}

/** Jawaban POST pengajuan publik di asal web korporat (Caddy), ditunggu sejak sebelum tombol kirim ditekan. */
export function tungguPengajuan(page: Page): Promise<Response> {
  return page.waitForResponse(
    (r) => r.request().method() === "POST" && new URL(r.url()).pathname === JALUR_PUBLIK_AJUKAN,
  );
}

/** Formulir `/bantuan-akses` terhidrasi (fieldset terkunci sampai JavaScript berjalan, KEPUTUSAN-1003). */
export async function bukaFormulirPublik(page: Page): Promise<void> {
  await page.goto(`${E2E.korporat()}/bantuan-akses`);
  await expect(page.getByRole("heading", { level: 1, name: "Ajukan pemulihan akses akun HR" })).toBeVisible();
  await expect(page.getByLabel("Email akun HR")).toBeEnabled();
}

/** Mengisi dan mengirim formulir publik dengan klik (bukan papan ketik); mengembalikan jawaban POST-nya. */
export async function ajukanPublik(page: Page, isian: IsianPemulihan): Promise<Response> {
  await bukaFormulirPublik(page);
  await page.getByLabel("Email akun HR").fill(isian.email);
  await page.getByLabel("Nama lengkap").fill(isian.nama);
  await page.getByRole("radio", { name: "Nomor WhatsApp hilang" }).check();
  await page.getByLabel("Keterangan (opsional)").fill(isian.keterangan);
  const jawaban = tungguPengajuan(page);
  await page.getByRole("button", { name: "Kirim permintaan" }).click();
  const r = await jawaban;
  await expect(page.getByRole("heading", { level: 1, name: "Permintaan diterima" })).toBeVisible();
  return r;
}

// ---------------------------------------------------------------- backoffice

const antreanDimuat = (r: Response): boolean =>
  r.request().method() === "GET" && new URL(r.url()).pathname === "/bff/backoffice/v1/corporate-access-recovery-requests";

/**
 * Memuat ulang antrean `/pemulihan-akses` (data terbaru, tanpa polling di layar) lalu membuka tab `label` (saringan
 * server; "Perlu diselidiki" = `investigate=true`). Kembali sesudah jawaban antrean tab itu tiba.
 */
export async function tabAntrean(page: Page, label: string): Promise<void> {
  const awal = page.waitForResponse(antreanDimuat);
  await page.goto(`${E2E.backoffice()}/pemulihan-akses`);
  await awal;
  const tab = page.getByRole("group", { name: "Saringan antrean" }).getByRole("button", { name: label, exact: true });
  if ((await tab.getAttribute("aria-pressed")) !== "true") {
    const muat = page.waitForResponse(antreanDimuat);
    await tab.click();
    await muat;
  }
  await expect(tab).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("region", { name: "Antrean", exact: true }).getByRole("table").or(page.getByRole("heading", { name: "Antrean kosong" }))).toBeVisible();
}

function regexAwal(teks: string): RegExp {
  return new RegExp(`^${teks.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`);
}

/** Baris antrean milik perusahaan `namaBadan` pada tab yang sedang terbuka. */
export function barisPerusahaan(page: Page, namaBadan: string): Locator {
  return page.getByRole("region", { name: "Antrean", exact: true }).getByRole("row").filter({ hasText: namaBadan });
}

/**
 * Membuka detail satu-satunya baris perusahaan `namaBadan` di tab yang sedang terbuka (detail hanya atas klik staf,
 * K-13); mengembalikan region detail dan ID permintaan dari judulnya.
 */
export async function bukaDetail(page: Page, namaBadan: string): Promise<{ detail: Locator; id: string }> {
  const tombol = page.getByRole("button", { name: regexAwal(`Buka permintaan ${namaBadan}`) });
  await expect(tombol).toHaveCount(1);
  await tombol.click();
  const detail = page.getByRole("region", { name: "Detail permintaan" });
  const judul = detail.getByRole("heading", { level: 2, name: /^Permintaan [0-9a-f-]{36}$/ });
  await expect(judul).toBeVisible();
  const id = (await judul.innerText()).replace(/^Permintaan /, "").trim();
  return { detail, id };
}

/** "Ambil" oleh Layanan Pelanggan (Baru → Menunggu verifikasi) di tab "Baru". */
export async function ambilPermintaan(page: Page, namaBadan: string): Promise<string> {
  await tabAntrean(page, "Baru");
  const { detail, id } = await bukaDetail(page, namaBadan);
  await detail.getByRole("button", { name: "Ambil", exact: true }).click();
  await expect(page.getByText("Permintaan menunggu verifikasi.", { exact: true })).toBeVisible();
  return id;
}

/** "Catat verifikasi" J1 hasil Berhasil memakai jawaban Konfirmasi rekan (Menunggu verifikasi → Terverifikasi). */
export async function catatJ1(page: Page, namaBadan: string): Promise<void> {
  await tabAntrean(page, "Menunggu verifikasi");
  const { detail } = await bukaDetail(page, namaBadan);
  await expect(detail.getByRole("listitem").filter({ hasText: /^Konfirmasi · / })).toHaveCount(1);
  await detail.getByRole("button", { name: "Catat verifikasi" }).click();
  await detail.getByRole("radio", { name: "J1 Konfirmasi HR rekan" }).check();
  await detail.getByRole("radio", { name: /^Konfirmasi · / }).check();
  await detail.getByRole("radio", { name: "Berhasil", exact: true }).check();
  await detail.getByRole("button", { name: "Simpan verifikasi" }).click();
  await expect(page.getByText("Verifikasi tercatat.", { exact: true })).toBeVisible();
}

// ---------------------------------------------------------------- member area HR (rekan)

/** Panel konfirmasi sebaris di halaman rekan (judul "Konfirmasi bahwa ... sendiri yang mengajukan permintaan ini?"). */
export function panelKonfirmasi(page: Page): Locator {
  return page.getByRole("group", { name: /^Konfirmasi bahwa .+ sendiri yang mengajukan permintaan ini\?$/ });
}

/** Jawaban POST jawaban rekan lewat BFF korporat. */
export function tungguJawabanRekan(page: Page): Promise<Response> {
  return page.waitForResponse(
    (r) => r.request().method() === "POST" && /\/bff\/v1\/corporate\/access-recovery-requests\/[^/]+\/peer-responses$/.test(new URL(r.url()).pathname),
  );
}

/**
 * Rekan mengonfirmasi satu-satunya permintaan yang menunggu jawabannya. Bila server meminta autentikasi ulang
 * (`401 2008`, jendela 5 menit), langkah "Masuk ulang" dijalankan lalu tombol ditekan sekali lagi. Dipakai untuk
 * permintaan kedua; skenario autentikasi ulang yang diperiksa langkah demi langkah ada di spesifikasinya sendiri.
 */
export async function konfirmasiRekan(page: Page, akun: Akun): Promise<void> {
  await page.goto(`${E2E.korporat()}${JALUR_REKAN}`);
  const menunggu = page.getByRole("region", { name: "Menunggu jawaban Anda" });
  await expect(menunggu.getByRole("listitem")).toHaveCount(1);
  await menunggu.getByRole("button", { name: "Konfirmasi", exact: true }).click();
  await panelKonfirmasi(page).getByRole("button", { name: "Ya, konfirmasi" }).click();
  const tercatat = page.getByText("Jawaban Anda tercatat.", { exact: true });
  const masukUlangPanel = page.getByRole("group", { name: "Masuk ulang" });
  await expect(tercatat.or(masukUlangPanel)).toBeVisible();
  if (await masukUlangPanel.isVisible()) {
    await masukUlangPanel.getByRole("button", { name: "Masuk ulang" }).click();
    await page.waitForURL((u) => u.origin === new URL(E2E.keycloak()).origin);
    await masukUlang(page, akun);
    await page.waitForURL((u) => u.origin === new URL(E2E.korporat()).origin && u.pathname === JALUR_REKAN);
    await panelKonfirmasi(page).getByRole("button", { name: "Ya, konfirmasi" }).click();
  }
  await expect(tercatat).toBeVisible();
}
