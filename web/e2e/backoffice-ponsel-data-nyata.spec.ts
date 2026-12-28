// TD-1701 (lanjutan TD-1542) dan TD-2000: E2E ponsel 390 px dengan data nyata (sintetis, dibuat lewat layar atau fixture
// berbentuk sama dengan tulisan aplikasi) untuk tujuh layar Back Office yang sebelumnya hanya disapu kosong oleh
// backoffice-ponsel-lebar.spec.ts: penyelesaian kasus, penutupan pesanan, rekonsiliasi pembayaran, pemulihan akses HR,
// verifikasi perusahaan, perubahan data perusahaan, dan konten. Setiap layar: halaman tidak melebar, wadah tabel tidak
// bergulir ke samping, kolom kunci tetap terlihat dan kolom sekunder berlabel di bawah sel utama (lib/tabel-ponsel.ts),
// serta aksi utama dapat dijangkau dan DITEKAN di 390 px (bukan hanya terlihat).
//
//   DN-1  penyelesaian kasus: antrean kasus dari penerimaan dana bernominal beda (fixture), Catat dari baris di 390 px,
//         formulir terisi dari kasus, disetujui Keuangan lain di 390 px; kasus keluar dari antrean (negatif).
//   DN-2  penutupan pesanan: invoice salah ditolak di isian (negatif), invoice Lunas (transfer lewat layar Keuangan)
//         diajukan dan disetujui Keuangan lain di 390 px; tabel pengajuan pola ponsel.
//   DN-3  rekonsiliasi (daftar): putaran TERJADWAL kemarin (job harian, TD-2000) dan dua hari lalu (tanpa temuan), lalu
//         "Jalankan sekarang" ditekan di 390 px (putaran manual sungguhan); ringkasan baris membedakan jenisnya.
//   DN-4  rekonsiliasi (detail terjadwal, TD-2000): bantuan "Job harian", periode tengah malam WIB, temuan tinggi
//         berlabel di 390 px; putaran terjadwal tanpa temuan = keadaan kosong; database menolak putaran terjadwal kedua
//         pada tanggal yang sama dan putaran terjadwal berpelaku (negatif).
//   DN-5  verifikasi perusahaan: dua pendaftaran sungguhan (web korporat); satu disetujui dari panel detail di 390 px.
//   DN-6  perubahan data perusahaan: HR mengajukan perubahan nama dan NPWP; antrean dan tabel banding di 390 px.
//   DN-7  pemulihan akses HR: permintaan publik sungguhan; antrean di 390 px, Ambil ditekan dari panel detail.
//   DN-8  konten: draf berjudul panjang, konten tayang, dan konten terhapus; daftar aktif (varian aksi-bawah) dan filter
//         Terhapus di 390 px; konten dibuat dan ditayangkan dari editor di 390 px.
//
// Tambahan TD-2501 (DN-5, DN-6, DN-7): panel detail antrean di 390 px tergulir ke layar dan judulnya menerima fokus.
// TD-2540 (DN-2, DN-3): "Lihat ›" tepat di bawah lencana status dan tinggi baris dibatasi. TD-2504 (DN-6): NPWP lama dan
// baru di tabel banding panel desktop 1440 masing-masing satu baris.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-ponsel-data-nyata.spec.ts` (stack sekali pakai).
// Cuplikan tinjauan visual 1440 dan 390 px hanya bila E2E_CUPLIKAN_TD1701=<direktori lokal> diisi.

import { expect, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { LABEL_DOKUMEN, aktivasiDariEmail, angka, dataPerusahaan, daftarPerusahaan, masuk, masukPertama, pngSintetis, unggahDokumen, type DataPerusahaan } from "./lib/alur.ts";
import { pasangTarifBayar, type MetodeUji } from "./lib/bayar.ts";
import { buatAdmin, passwordAcak } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn } from "./lib/katalog.ts";
import { kasusNominalBerbedaSql, putaranDitolak, putaranTerjadwalSql, tanggalBisnisWib } from "./lib/keuangan-ponsel.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";
import { lunasiLewatTransfer, perusahaanAktifSql, type PerusahaanUji } from "./lib/mutasi.ts";
import { ajukanPublik, tabAntrean } from "./lib/pemulihan.ts";
import { buatPemeriksa, DESKTOP, PONSEL } from "./lib/tabel-ponsel.ts";
import { invoiceLewatJatuhTempo, type InvoiceLama } from "./lib/tagihan.ts";

test.describe.configure({ mode: "serial" });

const DIR = process.env["E2E_CUPLIKAN_TD1701"] ?? "";
const { foto, periksaDesktop, periksaPonsel } = buatPemeriksa(DIR);
const BIAYA_VA = 2_500;
const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];

let keuangan: Page;
let keuangan2: Page;
let verifikator: Page;
let layanan: Page;
let konten: Page;
let hrR: Page;
let k: PerusahaanUji;
let invTutup: InvoiceLama;
let invKasus: InvoiceLama;
let putaranKemarin = "";
let putaranKosong = "";
let metodeVa: MetodeUji;
let perusahaanV: DataPerusahaan;
let perusahaanR: DataPerusahaan;

async function halamanBaru(browser: Browser): Promise<Page> {
  // bypassCSP: unggah bukti dan dokumen ke object storage uji http (TD-190) dan gaya font cuplikan.
  const c = await browser.newContext({ bypassCSP: true, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: DESKTOP });
  konteks.push(c);
  return c.newPage();
}

async function sebagai(browser: Browser, awalan: string, peran: Parameters<typeof buatAdmin>[1]): Promise<Page> {
  const admin = await buatAdmin(awalan, peran);
  const p = await halamanBaru(browser);
  await masuk(p, E2E.backoffice(), admin.akun);
  return p;
}

/** Perusahaan mendaftar sendiri lewat web korporat dan mengunggah tiga dokumen (Menunggu verifikasi). */
async function daftarSungguhan(browser: Browser, huruf: string): Promise<{ data: DataPerusahaan; hr: Page }> {
  const data = dataPerusahaan(huruf);
  const akun = akunBaru(data.emailHr, passwordAcak());
  const p = await halamanBaru(browser);
  await p.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p, data);
  await aktivasiDariEmail(p, akun, emailTerpakai);
  await masukPertama(p, E2E.korporat(), akun);
  await p.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(p, label, 64 + i * 37);
  return { data, hr: p };
}

/** Halaman tidak melebar di 390 px (tidak ada gulir mendatar seluruh halaman). */
async function tidakMelebar(p: Page, nama: string): Promise<void> {
  expect(await p.evaluate(() => document.documentElement.scrollWidth), `${nama}: halaman melebar di 390 px`).toBeLessThanOrEqual(PONSEL.width);
}

/**
 * Aksi dapat dijangkau di 390 px: tampak sesudah digulir, utuh di dalam lebar layar, dan cukup besar untuk disentuh.
 * `tautanTeks`: tautan teks sebaris yang satu-satunya target di barisnya; tinggi dicatat sebagai anotasi, tidak
 * diasersi (pengecualian jarak WCAG 2.2 SC 2.5.8).
 */
async function terjangkau(aksi: Locator, nama: string, tautanTeks = false): Promise<void> {
  await aksi.scrollIntoViewIfNeeded();
  await expect(aksi, nama).toBeVisible();
  await expect(aksi, nama).toBeInViewport({ ratio: 1 });
  const k = await aksi.boundingBox();
  expect(k, nama).not.toBeNull();
  expect(k?.x ?? -1, `${nama}: keluar tepi kiri`).toBeGreaterThanOrEqual(0);
  expect((k?.x ?? 0) + (k?.width ?? 999), `${nama}: keluar tepi kanan`).toBeLessThanOrEqual(PONSEL.width + 0.5);
  if (tautanTeks) {
    test.info().annotations.push({ type: "target", description: `${nama}: tinggi tautan teks ${String(Math.round(k?.height ?? 0))} px di 390 px` });
    return;
  }
  // WCAG 2.2 SC 2.5.8 (ukuran target minimum 24 x 24 px CSS).
  expect(k?.height ?? 0, `${nama}: target sentuh terlalu pendek`).toBeGreaterThanOrEqual(24);
}

/**
 * TD-2540: di daftar yang aksinya hanya "Lihat ›" (rekonsiliasi, penutupan), tautan berada di kolom kanan tepat di
 * bawah lencana status (kisi `bo-tabel--lihat-kanan`), bukan kolom sendiri yang menyempitkan sel utama; tinggi baris di
 * 390 px dibatasi supaya ringkasan tidak kembali memanjang.
 */
async function lihatDiBawahLencana(baris: Locator, lencana: Locator, lihat: Locator, nama: string, maksTinggi: number): Promise<void> {
  const [b, l, t] = await Promise.all([baris.boundingBox(), lencana.boundingBox(), lihat.boundingBox()]);
  expect(b !== null && l !== null && t !== null, nama).toBe(true);
  if (b === null || l === null || t === null) return;
  expect(t.y, `${nama}: Lihat tidak di bawah lencana`).toBeGreaterThanOrEqual(l.y + l.height - 1);
  expect(t.y - (l.y + l.height), `${nama}: Lihat jauh dari lencana`).toBeLessThanOrEqual(16);
  // Rata kanan dengan lencana (tautan memakai margin negatif 8 px sebesar padding-nya).
  expect(Math.abs(t.x + t.width - (l.x + l.width)), `${nama}: Lihat tidak rata kanan dengan lencana`).toBeLessThanOrEqual(12);
  test.info().annotations.push({ type: "baris", description: `${nama}: tinggi baris ${String(Math.round(b.height))} px di 390 px` });
  expect(b.height, `${nama}: baris terlalu tinggi di 390 px`).toBeLessThanOrEqual(maksTinggi);
}

/** TD-2501: panel detail antrean di 390 px digulir ke layar dan fokus pindah ke judulnya setelah Buka. */
async function panelDifokus(panel: Locator, nama: string): Promise<void> {
  const judul = panel.getByRole("heading", { level: 2 });
  await expect(judul, `${nama}: judul panel tidak menerima fokus`).toBeFocused();
  await expect(judul, `${nama}: judul panel tidak tergulir ke layar`).toBeInViewport({ ratio: 1 });
}

/** Jumlah baris teks yang dipakai isi sebuah elemen (kotak baris dari Range, bukan tinggi sel yang berpadding). */
async function jumlahBarisTeks(el: Locator): Promise<number> {
  return el.evaluate((e) => {
    const r = document.createRange();
    r.selectNodeContents(e);
    return new Set([...r.getClientRects()].map((k) => Math.round(k.top))).size;
  });
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(1_500_000);
  pasangTarifPpn(1_100);
  const paket = buatPaket({ awalan: "DataNyata", hargaRekanan: 300_000, marginBp: 1_000, min: 1, maks: 500, onsite: true });
  const metode = pasangTarifBayar(BIAYA_VA);
  metodeVa = metode;
  k = perusahaanAktifSql("Kenanga Prima Nusantara");
  invTutup = invoiceLewatJatuhTempo(k.nib, k.emailHr, paket.namaLayanan, 12, 0);
  invKasus = invoiceLewatJatuhTempo(k.nib, k.emailHr, paket.namaLayanan, 8, 2);
  keuangan = await sebagai(browser, "keuangan-nyata-1", ["finance"]);
  keuangan2 = await sebagai(browser, "keuangan-nyata-2", ["finance"]);
  verifikator = await sebagai(browser, "verifikator-nyata", ["verifier"]);
  layanan = await sebagai(browser, "layanan-nyata", ["customer_service"]);
  konten = await sebagai(browser, "konten-nyata", ["content"]);
  // Dana bernominal beda (antrean kasus), job harian kemarin yang menemukannya, dan job harian dua hari lalu tanpa temuan.
  const kasus = kasusNominalBerbedaSql(invKasus, k.emailHr, metode.kodeVa, BIAYA_VA, 50_000);
  // Urutan tulis = urutan job berjalan (daftar diurutkan menurut waktu catat): dua hari lalu dulu, lalu kemarin.
  putaranKosong = putaranTerjadwalSql(2);
  putaranKemarin = putaranTerjadwalSql(1, kasus);
  // Invoice Lunas lewat transfer di layar Keuangan (empat mata) untuk penutupan manual.
  await lunasiLewatTransfer(keuangan, keuangan2, invTutup, k.nama);
  // Dua pendaftaran sungguhan: V tetap menunggu verifikasi, R disetujui di DN-5 lalu dipakai DN-6 dan DN-7.
  perusahaanV = (await daftarSungguhan(browser, "V")).data;
  const r = await daftarSungguhan(browser, "R");
  perusahaanR = r.data;
  hrR = r.hr;
});

test.afterAll(async () => {
  for (const c of konteks) await c.close().catch(() => undefined);
});

test("DN-1: penyelesaian kasus: kasus dari dana bernominal beda dicatat dari baris dan disetujui Keuangan lain di 390 px; kasus keluar dari antrean", async () => {
  test.setTimeout(300_000);
  await keuangan.goto(`${E2E.backoffice()}/penyelesaian-kasus`);
  const kasus = keuangan.getByRole("table", { name: "Kasus belum dicatat" });
  await expect(kasus.getByText(invKasus.nomor)).toBeVisible();
  const hk = { nama: "dn1-kasus", sembunyi: ["Diterima", "Sebab", "Nominal"], kunci: ["Invoice"] };
  await periksaDesktop(keuangan, kasus, hk);
  await periksaPonsel(keuangan, kasus, hk);
  const baris = kasus.locator("tbody tr").filter({ hasText: invKasus.nomor });
  await expect(baris.locator(".rs-ringkas-ponsel")).toContainText("Nominal berbeda dari tagihan");
  const catat = baris.getByRole("link", { name: `Catat penyelesaian ${invKasus.nomor}` });
  await terjangkau(catat, "Catat");
  await catat.click();

  // Formulir terisi dari kasus (invoice terkunci) dan dapat diselesaikan di 390 px.
  await keuangan.waitForURL(/\/penyelesaian-kasus\/catat\?/);
  await expect(keuangan.getByLabel("Nomor invoice (opsional)")).toHaveValue(invKasus.nomor);
  await keuangan.getByLabel("Jenis kasus").selectOption({ label: "Nominal berbeda" });
  await keuangan.getByLabel("Pihak terkait").selectOption({ label: "Perusahaan" });
  await keuangan.getByLabel("Ringkasan penyelesaian").fill("Kekurangan bayar Rp50.000 disepakati ditagih ulang lewat transfer (uji ponsel).");
  await keuangan.getByLabel("Bukti penyelesaian").setInputFiles({ name: "bukti-penyelesaian.png", mimeType: "image/png", buffer: pngSintetis(81) });
  await tidakMelebar(keuangan, "formulir catat penyelesaian");
  await foto(keuangan, "dn1-catat-ponsel");
  const simpan = keuangan.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" });
  await terjangkau(simpan, "Simpan catatan");
  await simpan.click();
  await keuangan.waitForURL(/\/penyelesaian-kasus\/[0-9a-f-]{36}\?baru=1$/);
  const idCatatan = /\/penyelesaian-kasus\/([0-9a-f-]{36})/.exec(keuangan.url())?.[1] ?? "";
  await expect(keuangan.getByText("Catatan tersimpan dan menunggu persetujuan Keuangan lain.")).toBeVisible();
  // Pencatat sendiri tidak ditawari keputusan (empat mata).
  await expect(keuangan.getByRole("button", { name: "Setujui" })).toHaveCount(0);
  await tidakMelebar(keuangan, "detail catatan (pencatat)");

  await keuangan2.setViewportSize(PONSEL);
  await keuangan2.goto(`${E2E.backoffice()}/penyelesaian-kasus/${idCatatan}`);
  await expect(keuangan2.getByRole("heading", { level: 1, name: "Nominal berbeda" })).toBeVisible();
  await tidakMelebar(keuangan2, "detail catatan (penyetuju)");
  await foto(keuangan2, "dn1-detail-ponsel");
  const setujui = keuangan2.getByRole("button", { name: "Setujui" });
  await terjangkau(setujui, "Setujui catatan");
  await terjangkau(keuangan2.getByRole("button", { name: "Tolak" }), "Tolak catatan");
  await setujui.click();
  await expect(keuangan2.getByText("Catatan disetujui dan berlaku.")).toBeVisible();

  // Negatif: kasus yang sudah dicatat tidak lagi di antrean; catatan tampil dengan status Disetujui.
  await keuangan.setViewportSize(DESKTOP);
  await keuangan.goto(`${E2E.backoffice()}/penyelesaian-kasus`);
  await expect(keuangan.getByText("Tidak ada dana yang menunggu catatan penyelesaian.")).toBeVisible();
  const catatan = keuangan.getByRole("table", { name: "Catatan penyelesaian" });
  const hc = { nama: "dn1-catatan", sembunyi: ["Dicatat", "Invoice", "Pihak terkait", "Nominal"], kunci: ["Jenis kasus", "Status"] };
  await periksaDesktop(keuangan, catatan, hc);
  await periksaPonsel(keuangan, catatan, hc);
  const bc = catatan.locator("tbody tr").first();
  await expect(bc.locator(".rs-ringkas-ponsel")).toContainText(invKasus.nomor);
  await expect(bc.locator(".rs-badge", { hasText: "Disetujui" })).toBeVisible();
  await terjangkau(bc.getByRole("link", { name: /^Buka catatan/ }), "Lihat catatan");
  await keuangan.setViewportSize(DESKTOP);
  await keuangan2.setViewportSize(DESKTOP);
});

test("DN-2: penutupan pesanan: invoice salah ditolak di isian; invoice Lunas diajukan dan disetujui Keuangan lain di 390 px", async () => {
  test.setTimeout(300_000);
  await keuangan.setViewportSize(PONSEL);
  await keuangan.goto(`${E2E.backoffice()}/penutupan-pesanan`);
  await expect(keuangan.getByRole("heading", { level: 1, name: "Penutupan manual pesanan" })).toBeVisible();
  await tidakMelebar(keuangan, "penutupan (kosong)");
  const ajukan = keuangan.getByRole("button", { name: "Ajukan untuk persetujuan" });

  // Negatif: nomor invoice yang tidak ada ditolak di isiannya (422 per isian dari API), tanpa pengajuan.
  await keuangan.getByLabel("Nomor invoice").fill("IV-000000-000000");
  await keuangan.getByLabel("Alasan penutupan").fill("Uji nomor invoice yang tidak ada.");
  await terjangkau(ajukan, "Ajukan penutupan");
  await ajukan.click();
  await expect(keuangan.getByText("Nomor invoice tidak ditemukan")).toBeVisible();
  await expect(keuangan).toHaveURL(/\/penutupan-pesanan$/);
  await tidakMelebar(keuangan, "penutupan (galat isian)");

  await keuangan.getByLabel("Nomor invoice").fill(invTutup.nomor);
  await keuangan.getByLabel("Alasan penutupan").fill("Klinik pelaksana tidak dapat melayani pada periode yang disepakati; dana sudah dikembalikan di luar aplikasi (uji ponsel).");
  await foto(keuangan, "dn2-ajukan-ponsel");
  await ajukan.click();
  await keuangan.waitForURL(/\/penutupan-pesanan\/[0-9a-f-]{36}\?baru=1$/);
  const idPenutupan = /\/penutupan-pesanan\/([0-9a-f-]{36})/.exec(keuangan.url())?.[1] ?? "";
  await expect(keuangan.getByText("Pengajuan terkirim dan menunggu persetujuan Keuangan lain.")).toBeVisible();
  await expect(keuangan.getByRole("button", { name: "Setujui dan tutup pesanan" })).toHaveCount(0);
  await tidakMelebar(keuangan, "detail penutupan (pengaju)");

  await keuangan2.setViewportSize(PONSEL);
  await keuangan2.goto(`${E2E.backoffice()}/penutupan-pesanan/${idPenutupan}`);
  await expect(keuangan2.getByRole("heading", { level: 1, name: `Penutupan ${invTutup.nomor}` })).toBeVisible();
  await tidakMelebar(keuangan2, "detail penutupan (penyetuju)");
  await foto(keuangan2, "dn2-detail-ponsel");
  const setujui = keuangan2.getByRole("button", { name: "Setujui dan tutup pesanan" });
  await terjangkau(setujui, "Setujui penutupan");
  await terjangkau(keuangan2.getByRole("button", { name: "Tolak" }), "Tolak penutupan");
  await setujui.click();
  await expect(keuangan2.getByText("Pesanan ditutup manual. Invoice tetap Lunas; klinik dan HR diberi tahu.")).toBeVisible();

  await keuangan.setViewportSize(DESKTOP);
  await keuangan.goto(`${E2E.backoffice()}/penutupan-pesanan`);
  const tabel = keuangan.getByRole("table", { name: "Pengajuan penutupan" });
  const h = { nama: "dn2-pengajuan", sembunyi: ["Diajukan", "Status pesanan"], kunci: ["Invoice", "Pengajuan"] };
  await periksaDesktop(keuangan, tabel, h);
  await periksaPonsel(keuangan, tabel, h);
  const baris = tabel.locator("tbody tr").filter({ hasText: invTutup.nomor });
  await expect(baris.locator(".rs-badge", { hasText: "Disetujui" })).toBeVisible();
  await expect(baris.locator(".rs-ringkas-ponsel")).toContainText("Status pesanan");
  await terjangkau(baris.getByRole("link", { name: `Buka pengajuan ${invTutup.nomor}` }), "Lihat pengajuan");
  await lihatDiBawahLencana(baris, baris.locator(".rs-sel-status .rs-badge"), baris.getByRole("link", { name: `Buka pengajuan ${invTutup.nomor}` }), "pengajuan penutupan", 180);
  await keuangan.setViewportSize(DESKTOP);
  await keuangan2.setViewportSize(DESKTOP);
});

test("DN-3 (TD-2000): daftar rekonsiliasi: putaran job harian dan Jalankan sekarang di 390 px; ringkasan membedakan jenis putaran", async () => {
  test.setTimeout(300_000);
  const tabelNama = "Putaran rekonsiliasi pembayaran korporat, terbaru di atas";
  await keuangan.setViewportSize(PONSEL);
  await keuangan.goto(`${E2E.backoffice()}/rekonsiliasi-pembayaran`);
  const tabel = keuangan.getByRole("table", { name: tabelNama });
  await expect(tabel.locator("tbody tr")).toHaveCount(2);
  // Hanya putaran job harian: ringkasan ponsel menyebut "Job harian" pada setiap baris.
  for (const b of await tabel.locator("tbody tr").all()) await expect(b.locator(".rs-ringkas-ponsel")).toContainText("Job harian");
  await tidakMelebar(keuangan, "rekonsiliasi (hanya job harian)");

  // Putaran manual sungguhan dari tombol di 390 px (proses `api` memakai DOKU SIMULASI).
  const jalankan = keuangan.getByRole("button", { name: "Jalankan sekarang" });
  await terjangkau(jalankan, "Jalankan sekarang");
  await jalankan.click();
  await keuangan.waitForURL(/\/rekonsiliasi-pembayaran\/[0-9a-f-]{36}/);
  await expect(keuangan.getByText(/^Dijalankan Keuangan · /)).toBeVisible();
  await tidakMelebar(keuangan, "detail putaran manual");

  await keuangan.setViewportSize(DESKTOP);
  await keuangan.goto(`${E2E.backoffice()}/rekonsiliasi-pembayaran`);
  await expect(tabel.locator("tbody tr")).toHaveCount(3);
  const h = { nama: "dn3-rekonsiliasi", sembunyi: ["Jenis", "Percobaan dicek", "Pelunasan dibandingkan", "Selesai"], kunci: ["Tanggal bisnis", "Temuan"] };
  await periksaDesktop(keuangan, tabel, h);
  await periksaPonsel(keuangan, tabel, h);
  // Terbaru di atas (waktu catat): manual (hari ini), job harian kemarin (1 temuan tinggi), job dua hari lalu (tanpa temuan).
  const baris = tabel.locator("tbody tr");
  await expect(baris.nth(0).locator(".rs-ringkas-ponsel")).toContainText("Dijalankan Keuangan");
  await expect(baris.nth(1).locator(".rs-ringkas-ponsel")).toContainText("Job harian");
  await expect(baris.nth(2).locator(".rs-ringkas-ponsel")).toContainText("Job harian");
  for (const i of [0, 1, 2]) await expect(baris.nth(i).locator(".rs-ringkas-ponsel")).toContainText("SIMULASI");
  // Lencana temuan tetap di kolom sendiri, di dalam layar, dan satu baris (TD-2500: "1 tinggi" tidak dipecah).
  const sel = baris.nth(1).locator(".rs-badge--utuh");
  await expect(sel).toHaveText(/1 tinggi/);
  const lencana = await sel.boundingBox();
  expect((lencana?.x ?? 999) + (lencana?.width ?? 0)).toBeLessThanOrEqual(PONSEL.width + 0.5);
  const tinggiBaris = await sel.evaluate((e) => parseFloat(getComputedStyle(e).lineHeight));
  expect(lencana?.height ?? 999, "lencana temuan satu baris").toBeLessThan(tinggiBaris * 2);
  // TD-2503: detail dibuka lewat "Lihat ›" (pola daftar Back Office lain), satu-satunya tautan di baris.
  await expect(baris.nth(1).getByRole("link")).toHaveCount(1);
  const lihat = baris.nth(1).getByRole("link", { name: /^Buka putaran .+, Job harian, selesai / });
  await expect(lihat).toHaveText("Lihat");
  await terjangkau(lihat, "Lihat putaran kemarin");
  await lihatDiBawahLencana(baris.nth(1), sel, lihat, "putaran kemarin", 180);
  await lihat.click();
  await keuangan.waitForURL(`**/rekonsiliasi-pembayaran/${putaranKemarin}`);
  await expect(keuangan.getByText(/^Job harian · /)).toBeVisible();
  await keuangan.setViewportSize(DESKTOP);
});

test("DN-4 (TD-2000): detail putaran job harian di 390 px: bantuan Job harian dan periode WIB, temuan tinggi berlabel; putaran kosong; database menolak putaran terjadwal ganda dan berpelaku", async () => {
  await keuangan.setViewportSize(DESKTOP);
  await keuangan.goto(`${E2E.backoffice()}/rekonsiliasi-pembayaran/${putaranKemarin}`);
  // Bantuan judul: jenis "Job harian", periode pelunasan tengah malam WIB kemarin sampai tengah malam WIB hari ini.
  const bantu = keuangan.getByText(/^Job harian · /);
  await expect(bantu).toBeVisible();
  await expect(bantu).toContainText(/pelunasan .+? 00\.00 WIB sampai .+? 00\.00 WIB/);
  await expect(keuangan.getByText("Ada temuan tingkat tinggi")).toBeVisible();
  const cek = keuangan.getByRole("table", { name: "Cek status percobaan pembayaran" });
  await expect(cek.getByText(invKasus.nomor)).toBeVisible();
  // TD-2502: Keuangan membaca nama metode yang dilihat HR (nama tarif terkunci), bukan kode metode mentah.
  await expect(cek.getByText(new RegExp(`^${metodeVa.namaVa} · KP-`))).toBeVisible();
  await expect(cek).not.toContainText(metodeVa.kodeVa);
  const h = { nama: "dn4-terjadwal-temuan", sembunyi: ["Temuan", "Status di aplikasi", "Status payment gateway", "Nominal"], kunci: ["Tingkat", "Invoice dan perusahaan"] };
  await periksaDesktop(keuangan, cek, h);
  await periksaPonsel(keuangan, cek, h);
  await tidakMelebar(keuangan, "detail putaran job harian");
  const lencana = await cek.locator("tbody tr .rs-sel-tingkat .rs-badge").first().boundingBox();
  expect((lencana?.x ?? 999) + (lencana?.width ?? 0)).toBeLessThanOrEqual(PONSEL.width + 0.5);
  // Putaran job harian tidak menampilkan pemeriksaan biaya bila tidak ada pelunasan pada periodenya.
  await expect(keuangan.getByRole("table", { name: "Biaya payment gateway per pelunasan" })).toHaveCount(0);

  // Hari tanpa pembayaran: keadaan kosong, bukan tabel kosong, dan halaman tetap selebar layar.
  await keuangan.goto(`${E2E.backoffice()}/rekonsiliasi-pembayaran/${putaranKosong}`);
  await expect(keuangan.getByText(/^Job harian · /)).toBeVisible();
  await expect(keuangan.getByRole("heading", { name: "Tidak ada yang perlu dicocokkan" })).toBeVisible();
  await expect(keuangan.getByRole("table")).toHaveCount(0);
  await tidakMelebar(keuangan, "detail putaran job harian kosong");
  await foto(keuangan, "dn4-terjadwal-kosong-ponsel");

  // Negatif: satu putaran terjadwal per tanggal bisnis, dan putaran terjadwal tidak berpelaku (invarian database).
  expect(tanggalBisnisWib(1)).toMatch(/^\d{4}-\d{2}-\d{2}$/);
  expect(putaranDitolak("terjadwal_ganda", 1)).toBe(true);
  expect(putaranDitolak("terjadwal_berpelaku", 5)).toBe(true);
  await keuangan.goto(`${E2E.backoffice()}/rekonsiliasi-pembayaran`);
  await expect(keuangan.getByRole("table", { name: "Putaran rekonsiliasi pembayaran korporat, terbaru di atas" }).locator("tbody tr")).toHaveCount(3);
  await keuangan.setViewportSize(DESKTOP);
});

test("DN-5: verifikasi perusahaan: antrean dua pendaftaran sungguhan di 390 px; satu disetujui dari panel detail di 390 px", async () => {
  test.setTimeout(300_000);
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  const tabel = verifikator.getByRole("table", { name: "Antrean verifikasi perusahaan" });
  await expect(tabel.locator("tbody tr").filter({ hasText: perusahaanV.namaBadan })).toHaveCount(1);
  await expect(tabel.locator("tbody tr").filter({ hasText: perusahaanR.namaBadan })).toHaveCount(1);
  const h = { nama: "dn5-verifikasi", sembunyi: ["Diajukan (WIB)", "NIB", "Sumber"], kunci: ["Badan usaha", "Aksi"] };
  await periksaDesktop(verifikator, tabel, h);
  await periksaPonsel(verifikator, tabel, h);
  // NIB tetap termasking di ringkasan ponsel.
  const ringkas = (await tabel.locator("tbody tr").filter({ hasText: perusahaanV.namaBadan }).locator(".rs-ringkas-ponsel").innerText()).trim();
  expect(ringkas).toContain("NIB");
  expect(ringkas).not.toContain(perusahaanV.nib);

  const buka = verifikator.getByRole("button", { name: `Buka pengajuan ${perusahaanR.namaBadan}` });
  await terjangkau(buka, "Buka pengajuan");
  await buka.click();
  const detail = verifikator.getByRole("region", { name: "Detail perusahaan" });
  await expect(detail.getByRole("heading", { level: 2 })).toBeVisible();
  await panelDifokus(detail, "detail verifikasi perusahaan");
  await tidakMelebar(verifikator, "detail verifikasi perusahaan");
  await foto(verifikator, "dn5-detail-ponsel");
  const setujui = detail.getByRole("button", { name: "Setujui" });
  await terjangkau(setujui, "Setujui perusahaan");
  await terjangkau(detail.getByRole("button", { name: "Tolak" }), "Tolak perusahaan");
  await setujui.click();
  await expect(verifikator.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
  // Negatif: perusahaan yang sudah diputuskan keluar dari antrean; yang lain tetap.
  await expect(tabel.locator("tbody tr").filter({ hasText: perusahaanR.namaBadan })).toHaveCount(0);
  await expect(tabel.locator("tbody tr").filter({ hasText: perusahaanV.namaBadan })).toHaveCount(1);
  await verifikator.setViewportSize(DESKTOP);
});

test("DN-6: perubahan data perusahaan: pengajuan HR sungguhan; antrean dan tabel banding di 390 px tanpa melebar", async () => {
  test.setTimeout(300_000);
  const namaBaru = `PT Uji Sintetis Kenanga Raya Nusantara Sejahtera ${angka(4)}`;
  const npwpBaru = angka(16);
  await hrR.goto(`${E2E.korporat()}/profil-perusahaan`);
  await hrR.getByRole("button", { name: "Ajukan perubahan nama, NIB, atau NPWP" }).click();
  const form = hrR.getByRole("form", { name: "Ajukan perubahan data perusahaan" });
  await form.getByLabel("Nama badan usaha").fill(namaBaru);
  await form.getByLabel("NPWP baru (opsional)").fill(npwpBaru);
  await form.getByLabel("Dokumen NPWP").setInputFiles({ name: "npwp-baru.png", mimeType: "image/png", buffer: pngSintetis(133) });
  await form.getByRole("button", { name: "Kirim pengajuan" }).click();
  await expect(hrR.getByText("Pengajuan terkirim")).toBeVisible({ timeout: 30_000 });

  await verifikator.goto(`${E2E.backoffice()}/perubahan-data-perusahaan`);
  const tabel = verifikator.getByRole("table", { name: "Antrean perubahan data perusahaan" });
  await expect(tabel.locator("tbody tr").filter({ hasText: perusahaanR.namaBadan })).toHaveCount(1);
  const h = { nama: "dn6-perubahan", sembunyi: ["Diajukan (WIB)", "Yang berubah"], kunci: ["Badan usaha", "Aksi"] };
  await periksaDesktop(verifikator, tabel, h);
  await periksaPonsel(verifikator, tabel, h);
  await expect(tabel.locator("tbody tr").filter({ hasText: perusahaanR.namaBadan }).locator(".rs-ringkas-ponsel")).toContainText("Nama badan usaha, NPWP");

  const buka = verifikator.getByRole("button", { name: `Buka pengajuan ${perusahaanR.namaBadan}` });
  await terjangkau(buka, "Buka pengajuan perubahan");
  await buka.click();
  const panel = verifikator.getByRole("region", { name: "Detail pengajuan" });
  const banding = panel.getByRole("table", { name: "Perubahan yang diajukan" });
  await expect(banding.getByTestId("baru-legal_name")).toHaveText(namaBaru);
  await panelDifokus(panel, "detail perubahan data");
  await expect(banding.getByTestId("baru-npwp")).toHaveText(npwpBaru);
  await tidakMelebar(verifikator, "detail perubahan data");
  // Tabel banding pola tabel ringkas (TD-1701): di ponsel hanya kolom Data; nilai lama dan baru berlabel satu baris
  // penuh di bawahnya. NPWP baru (16 digit) tidak terpecah: satu baris teks.
  const hb = { nama: "dn6-banding", sembunyi: ["Saat ini", "Diajukan"], kunci: ["Data"] };
  await periksaDesktop(verifikator, banding, hb);
  // TD-2504: di panel desktop 1440 NPWP lama dan baru masing-masing satu baris (tidak dipecah overflow-wrap).
  expect(await jumlahBarisTeks(banding.getByTestId("lama-npwp")), "NPWP lama terpecah di desktop").toBe(1);
  expect(await jumlahBarisTeks(banding.getByTestId("baru-npwp")), "NPWP baru terpecah di desktop").toBe(1);
  await periksaPonsel(verifikator, banding, hb);
  const npwp = banding.locator("tbody tr").filter({ hasText: "NPWP" }).locator(".rs-ringkas-ponsel dd strong");
  await expect(npwp).toHaveText(npwpBaru);
  const garis = await npwp.evaluate((e) => Math.round(e.getBoundingClientRect().height / parseFloat(getComputedStyle(e).lineHeight)));
  expect(garis, "NPWP baru terpecah lebih dari satu baris di 390 px").toBe(1);
  await expect(banding.locator("tbody tr").filter({ hasText: "Nama badan usaha" }).locator(".rs-ringkas-ponsel")).toContainText(perusahaanR.namaBadan);
  await foto(verifikator, "dn6-detail-ponsel");
  await terjangkau(panel.getByRole("button", { name: "Setujui" }), "Setujui perubahan");
  await terjangkau(panel.getByRole("button", { name: "Tolak" }), "Tolak perubahan");
  await verifikator.setViewportSize(DESKTOP);
});

test("DN-7: pemulihan akses HR: permintaan publik sungguhan; antrean di 390 px dan Ambil ditekan dari panel detail", async ({ browser }) => {
  test.setTimeout(300_000);
  const publik = await halamanBaru(browser);
  const r = await ajukanPublik(publik, { email: perusahaanR.emailHr, nama: perusahaanR.namaHr, keterangan: "Ponsel kantor hilang (uji ponsel Back Office)." });
  expect(r.status()).toBe(202);

  await tabAntrean(layanan, "Baru");
  const tabel = layanan.getByRole("region", { name: "Antrean", exact: true }).getByRole("table", { name: "Permintaan pemulihan akses HR" });
  const baris = tabel.locator("tbody tr").filter({ hasText: perusahaanR.namaBadan });
  await expect(baris).toHaveCount(1);
  const h = { nama: "dn7-pemulihan", sembunyi: ["Diperbarui (WIB)", "Akun", "Kanal"], kunci: ["Perusahaan", "Status", "Aksi"] };
  await periksaDesktop(layanan, tabel, h);
  await periksaPonsel(layanan, tabel, h);
  // Email pemohon hanya tampil tersamar di ringkasan ponsel.
  const ringkas = (await baris.locator(".rs-ringkas-ponsel").innerText()).trim();
  expect(ringkas).toContain("Akun");
  expect(ringkas).not.toContain(perusahaanR.emailHr);
  const lencana = await baris.locator(".rs-badge:visible").first().boundingBox();
  expect((lencana?.x ?? 999) + (lencana?.width ?? 0)).toBeLessThanOrEqual(PONSEL.width + 0.5);

  const buka = baris.getByRole("button", { name: /^Buka permintaan / });
  await terjangkau(buka, "Buka permintaan");
  await buka.click();
  const detail = layanan.getByRole("region", { name: "Detail permintaan" });
  await expect(detail.getByRole("heading", { level: 2 })).toBeVisible();
  await panelDifokus(detail, "detail pemulihan");
  await tidakMelebar(layanan, "detail pemulihan");
  await foto(layanan, "dn7-detail-ponsel");
  const ambil = detail.getByRole("button", { name: "Ambil" });
  await terjangkau(ambil, "Ambil permintaan");
  await ambil.click();
  await expect(layanan.getByText("Permintaan menunggu verifikasi.")).toBeVisible();
  // Negatif: permintaan yang sudah diambil keluar dari tab Baru.
  await expect(tabel.locator("tbody tr").filter({ hasText: perusahaanR.namaBadan })).toHaveCount(0);
  await layanan.setViewportSize(DESKTOP);
});

test("DN-8: konten: dibuat dan ditayangkan dari editor di 390 px; daftar aktif (aksi-bawah) dan filter Terhapus di 390 px", async () => {
  test.setTimeout(300_000);
  const n = angka(6);
  const judulPanjang = `Panduan lengkap menyiapkan pemeriksaan kesehatan berkala karyawan beserta keluarga di klinik rekanan ${n}`;
  const judulTayang = `Menjaga pola tidur selama musim hujan ${n}`;
  const judulHapus = `Pengumuman jam layanan sintetis ${n}`;

  const buat = async (judul: string): Promise<void> => {
    await konten.goto(`${E2E.backoffice()}/konten/baru`);
    await expect(konten.getByRole("heading", { level: 1, name: "Buat konten" })).toBeVisible();
    await konten.getByLabel("Judul").fill(judul);
    await konten.getByLabel("Jenis").selectOption({ label: "Artikel" });
    await konten.getByLabel("Kanal").selectOption({ label: "Aplikasi dan situs" });
    await konten.getByLabel("Halaman situs tujuan").selectOption({ label: "Artikel/berita" });
    await konten.getByLabel("Isi (Markdown)").fill(`## Ringkasan\n\nIsi uji ponsel ${n}.`);
    const simpan = konten.getByRole("button", { name: "Simpan draf" });
    if (konten.viewportSize()?.width === PONSEL.width) {
      await tidakMelebar(konten, "editor konten (baru)");
      await terjangkau(simpan, "Simpan draf");
    }
    await simpan.click();
    await konten.waitForURL(/\/konten\/[0-9a-f-]{36}$/);
  };

  // Konten tayang dibuat seluruhnya di 390 px.
  await konten.setViewportSize(PONSEL);
  await buat(judulTayang);
  await expect(konten.getByRole("heading", { level: 1, name: `Ubah konten: ${judulTayang}` })).toBeVisible();
  await tidakMelebar(konten, "editor konten (draf)");
  await foto(konten, "dn8-editor-ponsel");
  const tayangkan = konten.getByRole("button", { name: "Tayangkan" });
  await terjangkau(tayangkan, "Tayangkan");
  await tayangkan.click();
  const dialog = konten.getByRole("alertdialog");
  await terjangkau(dialog.getByRole("button", { name: "Tayangkan" }), "Tayangkan (dialog)");
  await dialog.getByRole("button", { name: "Tayangkan" }).click();
  await expect(konten.getByText("Konten ditayangkan.")).toBeVisible();
  await konten.setViewportSize(DESKTOP);
  await buat(judulPanjang);
  await buat(judulHapus);

  await konten.goto(`${E2E.backoffice()}/konten`);
  await expect(konten.getByLabel("Memuat daftar konten")).toHaveCount(0);
  const tabel = konten.getByRole("table", { name: "Daftar konten" });
  const h = { nama: "dn8-konten", sembunyi: ["Jenis", "Kanal", "Halaman situs", "Tayang sejak"], kunci: ["Judul", "Status", "Aksi"] };
  await periksaDesktop(konten, tabel, h);
  await periksaPonsel(konten, tabel, h);
  // Judul panjang membungkus di dalam baris; Ubah dan Hapus satu baris penuh di bawahnya (varian aksi-bawah).
  const panjang = tabel.locator("tbody tr").filter({ hasText: judulPanjang });
  const ubah = panjang.getByRole("link", { name: "Ubah" });
  await terjangkau(ubah, "Ubah konten");
  await terjangkau(panjang.getByRole("button", { name: "Hapus" }), "Hapus konten");
  // Sel utama `display: contents` di varian ini (tanpa kotak): bandingkan dengan ringkasan berlabel di dalamnya.
  const kRingkas = await panjang.locator(".rs-ringkas-ponsel").boundingBox();
  const kUbah = await ubah.boundingBox();
  expect((kUbah?.y ?? 0) >= (kRingkas?.y ?? 999) + (kRingkas?.height ?? 0), "Ubah di bawah ringkasan").toBe(true);
  await expect(tabel.locator("tbody tr").filter({ hasText: judulTayang }).locator(".rs-badge:visible").first()).toBeVisible();

  // Hapus dengan alasan dari dialog di 390 px, lalu filter Terhapus (varian dasar).
  const alasan = `Jam layanan sudah berubah ${n}`;
  await tabel.locator("tbody tr").filter({ hasText: judulHapus }).getByRole("button", { name: "Hapus" }).click();
  const dHapus = konten.getByRole("alertdialog");
  await dHapus.getByLabel("Alasan (wajib)").fill(alasan);
  await terjangkau(dHapus.getByRole("button", { name: "Hapus" }), "Hapus (dialog)");
  await tidakMelebar(konten, "dialog hapus konten");
  await dHapus.getByRole("button", { name: "Hapus" }).click();
  await expect(konten.getByText("Konten dihapus. Konten dapat dipulihkan dari filter Terhapus.")).toBeVisible();
  // TD-2506: di 390 px empat filter terlipat di balik tombol Filter; daftar langsung terlihat di bawahnya.
  const tombolFilter = konten.getByRole("button", { name: /^Filter/ });
  await expect(tombolFilter).toHaveAttribute("aria-expanded", "false");
  await expect(tombolFilter).toContainText("Semua konten");
  await expect(konten.getByLabel("Status")).toBeHidden();
  await terjangkau(tombolFilter, "Tombol Filter");
  await tombolFilter.click();
  await expect(tombolFilter).toHaveAttribute("aria-expanded", "true");
  await konten.getByLabel("Status").selectOption({ label: "Terhapus" });
  await expect(tombolFilter).toContainText("Status: Terhapus");
  const terhapus = konten.getByRole("table", { name: "Daftar konten" });
  await expect(terhapus.locator("tbody tr").filter({ hasText: judulHapus })).toHaveCount(1);
  const ht = { nama: "dn8-konten-terhapus", sembunyi: ["Dihapus", "Alasan"], kunci: ["Judul", "Aksi"] };
  await periksaPonsel(konten, terhapus, ht);
  await expect(terhapus.locator("tbody tr").filter({ hasText: judulHapus }).locator(".rs-ringkas-ponsel")).toContainText(alasan);
  await terjangkau(terhapus.locator("tbody tr").filter({ hasText: judulHapus }).getByRole("button", { name: "Pulihkan" }), "Pulihkan konten");
  // Dilipat lagi: ringkasan tetap menyebut filter aktif. Desktop: tombol tidak ada, keempat filter selalu terbuka.
  await tombolFilter.click();
  await expect(konten.getByLabel("Status")).toBeHidden();
  await expect(tombolFilter).toContainText("Status: Terhapus");
  await foto(konten, "dn8-konten-filter-terlipat-ponsel");
  await konten.setViewportSize(DESKTOP);
  await expect(tombolFilter).toBeHidden();
  for (const l of ["Kanal", "Status", "Halaman situs", "Jenis"]) await expect(konten.getByRole("group", { name: "Saring konten" }).getByLabel(l)).toBeVisible();
  await foto(konten, "dn8-konten-terhapus-desktop");
});
