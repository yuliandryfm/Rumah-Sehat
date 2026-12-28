// US-1910 (BR-141): uji ujung ke ujung mutasi bank dan pelunasan di peramban sungguhan: Keuangan mencatat mutasi
// dengan bukti transfer (AC1, AC8), transfer ganda ditolak, persetujuan orang kedua dengan centang rekening koran dan
// larangan menyetujui catatan sendiri (AC6, AC7), alokasi kurang bayar menandai "Dibayar sebagian" (AC3, Q2 = b: nominal
// di atas sisa tagihan ditolak), alokasi lintas perusahaan wajib dikonfirmasi (Q5 = A), pelunasan membuat invoice Lunas
// dan pesanan "Lunas, menunggu jadwal" (AC2), pembalik alokasi setelah Lunas mengembalikan invoice Terbit selama pesanan
// belum terjadwal dan ditolak sesudahnya (AC5, Q3 = A), peran lain ditolak, dan audit E-08/E-05 tanpa nomor rekening.
// Tambahan TD-2501/TD-2620 (MB-2): panel Periksa antrean persetujuan di 390 px tergulir ke layar dan judulnya difokus.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-mutasi.spec.ts` (stack sekali pakai; KEPUTUSAN-816/820),
// bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi keadaan, mode serial. Tangkapan layar untuk
// laporan desain hanya bila `E2E_TANGKAPAN=<direktori>` diisi.

import { expect, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { masuk, pngSintetis } from "./lib/alur.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn, rupiah } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { jadwalkanPesanan, perusahaanAktifSql, tangkap, type PerusahaanUji } from "./lib/mutasi.ts";
import { invoiceLewatJatuhTempo, type InvoiceLama } from "./lib/tagihan.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
const LEBIH = 50_000;
const SEBAGIAN = 10_000;
const LINTAS = 1_000;
/** 4 digit terakhir rekening pengirim (sintetis; dibentuk dari angka agar tidak terbaca sebagai kode respons). */
const AKHIR_REKENING = String(918).padStart(4, "0");
let a: PerusahaanUji;
let b: PerusahaanUji;
let invA: InvoiceLama;
let invB: InvoiceLama;
let k1: Page;
let k2: Page;
let verifikator: Page;
let idMutasi = "";
const referensi = `MLN-E2E-${String(Date.now()).slice(-8)}`;

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

function status(id: string, tabel: "b2b_invoice_state" | "corporate_order_state"): string {
  return tabel === "b2b_invoice_state"
    ? sql(E2E.dbSuperuser(), "SELECT status FROM app.b2b_invoice_state WHERE b2b_invoice_id = :'id'", { id })
    : sql(
        E2E.dbSuperuser(),
        "SELECT s.status FROM app.corporate_order_state s JOIN app.b2b_invoice i ON i.corporate_order_id = s.corporate_order_id WHERE i.id = :'id'",
        { id },
      );
}

/** Penyetuju (`k2`) membuka antrean, memilih butir berisi `teks`, mencentang, lalu menyetujui. */
async function setujui(teks: string, pesanSukses: RegExp): Promise<void> {
  await k2.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await k2.getByRole("list", { name: "Menunggu persetujuan" }).getByRole("button", { name: new RegExp(teks) }).first().click();
  await k2.getByRole("checkbox").check();
  await k2.getByRole("button", { name: "Setujui" }).click();
  await expect(k2.getByText(pesanSukses)).toBeVisible();
}

/** Tangkapan viewport apa adanya (posisi gulir dipertahankan, beda dengan `tangkap`) bila `E2E_TANGKAPAN` diisi. */
async function fotoLayar(page: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_TANGKAPAN"];
  if (dir === undefined || dir === "") return;
  await page.screenshot({ path: `${dir}/${nama}.png` });
}

/** Membuka halaman alokasi dan menunggu pencarian awal (dari berita transfer) selesai agar tidak menimpa pencarian uji. */
async function bukaAlokasi(): Promise<void> {
  await k1.goto(`${E2E.backoffice()}/mutasi-bank/${idMutasi}/alokasi`);
  await expect(k1.getByLabel("Cari invoice (nomor atau perusahaan)")).toBeVisible();
  await expect(k1.getByLabel("Memuat invoice")).toHaveCount(0);
}

/** Tombol pembalik alokasi pelunasan invA (nominal total - SEBAGIAN) yang masih Berlaku. */
function tombolBalikPelunasan(): Locator {
  return k1
    .getByRole("row")
    .filter({ hasText: rupiah(invA.total - SEBAGIAN) })
    .getByRole("button", { name: `Balik alokasi ke ${invA.nomor}` });
}

/** Pencatat (`k1`) mengalokasikan `nominal` dari mutasi ke invoice `nomor`. */
async function alokasikan(nomor: string, nominal: number, konfirmasiLintas = false): Promise<void> {
  await bukaAlokasi();
  await k1.getByLabel("Cari invoice (nomor atau perusahaan)").fill(nomor);
  await k1.getByRole("button", { name: "Cari", exact: true }).click();
  await k1.getByLabel(`Pilih ${nomor}`).check();
  await k1.getByLabel(`Nominal untuk ${nomor}`).fill(String(nominal));
  if (konfirmasiLintas) await k1.getByLabel(/Saya sudah memastikan transfer ini/).check();
  await k1.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await k1.waitForURL((u) => u.pathname === `/mutasi-bank/${idMutasi}`);
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  pasangTarifPpn(1_000);
  const paket = buatPaket({ awalan: "Mutasi", hargaRekanan: 10_010, marginBp: 1_000, min: 1, maks: 50, onsite: false });
  a = perusahaanAktifSql("Andalan");
  b = perusahaanAktifSql("Bersama");
  invA = invoiceLewatJatuhTempo(a.nib, a.emailHr, paket.namaLayanan, 4, 0);
  invB = invoiceLewatJatuhTempo(b.nib, b.emailHr, paket.namaLayanan, 4, 0);
  const [f1, f2, v] = [await buatAdmin("keuangan-mutasi-1", ["finance"]), await buatAdmin("keuangan-mutasi-2", ["finance"]), await buatAdmin("verifikator-mutasi", ["verifier"])];
  k1 = await konteksBaru(browser, true);
  await masuk(k1, E2E.backoffice(), f1.akun);
  k2 = await konteksBaru(browser, true);
  await masuk(k2, E2E.backoffice(), f2.akun);
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("MB-1: Keuangan mencatat mutasi dengan bukti transfer; transfer yang sama ditolak sebagai ganda (AC1, AC8)", async () => {
  const isi = async (): Promise<void> => {
    await k1.goto(`${E2E.backoffice()}/mutasi-bank`);
    await k1.getByRole("link", { name: "Catat mutasi" }).click();
    await expect(k1.getByRole("heading", { level: 1, name: "Catat mutasi" })).toBeVisible();
    await expect(k1.getByLabel("Rekening tujuan")).toHaveValue(/•••• 0000$/);
    await k1.getByLabel("Referensi bank").fill(referensi);
    await k1.getByLabel("Nominal (Rp)").fill(String(invA.total + LEBIH));
    await k1.getByLabel("Nama pengirim").fill(a.nama.toUpperCase());
    await k1.getByLabel("4 digit terakhir rekening pengirim").fill(AKHIR_REKENING);
    await k1.getByLabel("Berita transfer (opsional)").fill(invA.nomor);
    await k1.getByLabel("Berkas bukti transfer").setInputFiles({ name: "bukti-transfer.png", mimeType: "image/png", buffer: pngSintetis(91) });
  };
  await isi();
  await tangkap(k1, "01-catat-mutasi");
  await k1.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await k1.waitForURL(/\/mutasi-bank\/[0-9a-f-]{36}\?baru=1$/);
  idMutasi = /\/mutasi-bank\/([0-9a-f-]{36})/.exec(k1.url())?.[1] ?? "";
  await expect(k1.getByText("Mutasi tersimpan dan menunggu persetujuan Keuangan lain atau Super Admin.")).toBeVisible();
  await expect(k1.getByText("Menunggu persetujuan").first()).toBeVisible();
  await tangkap(k1, "02-detail-mutasi-menunggu");

  await isi();
  await k1.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await expect(k1.getByText("Mutasi ini sudah tercatat")).toBeVisible();
  await expect(k1.getByText("Referensi ini sudah tercatat untuk tanggal valuta dan rekening yang sama.")).toBeVisible();
  await tangkap(k1, "03-catat-mutasi-ganda");
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.bank_statement_entry WHERE bank_reference = :'r'", { r: referensi.toUpperCase() })).toBe("1");
  // Nomor rekening pengirim lengkap tidak pernah disimpan: hanya 4 digit.
  expect(sql(E2E.dbSuperuser(), "SELECT payer_account_last4 FROM app.bank_statement_entry WHERE id = :'id'", { id: idMutasi })).toBe(AKHIR_REKENING);
});

test("MB-2: pencatat tidak dapat menyetujui catatannya; orang kedua wajib mencentang rekening koran (AC6, AC7)", async () => {
  await k1.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await k1.getByRole("list", { name: "Menunggu persetujuan" }).getByRole("button", { name: new RegExp(`${referensi.toUpperCase()}.*catatan Anda`) }).click();
  await expect(k1.getByText("Anda yang mencatat langkah ini, jadi keputusannya perlu Keuangan lain atau Super Admin.")).toBeVisible();
  await expect(k1.getByRole("button", { name: "Setujui" })).toHaveCount(0);
  await tangkap(k1, "04-persetujuan-catatan-sendiri");

  // TD-2501/TD-2620: di 390 px panel Periksa turun di bawah daftar; mengetuk butir menggulir panel ke layar dan memfokus
  // judulnya. Pilihan otomatis saat halaman dibuka tidak menggulir (daftar tetap terlihat); desktop tidak berubah.
  const butir = k2.getByRole("list", { name: "Menunggu persetujuan" }).getByRole("button", { name: new RegExp(referensi.toUpperCase()) });
  const judul = k2.getByRole("heading", { level: 2, name: new RegExp(`^Periksa mutasi ${referensi.toUpperCase()}`) });
  await k2.setViewportSize({ width: 390, height: 844 });
  await k2.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await expect(judul).toBeAttached();
  await expect(judul, "pilihan otomatis memindah fokus").not.toBeFocused();
  expect(await k2.evaluate(() => window.scrollY), "pilihan otomatis menggulir halaman").toBe(0);
  await expect(butir).toBeInViewport();
  await fotoLayar(k2, "16-persetujuan-ponsel-awal");
  await butir.click();
  await expect(judul, "judul panel tidak menerima fokus di 390 px").toBeFocused();
  await expect(judul, "judul panel tidak tergulir ke layar di 390 px").toBeInViewport({ ratio: 1 });
  // Gulir halus selesai: halaman benar-benar bergulir dan tepi atas panel di awal layar (scroll-margin-top 12 px), atau
  // halaman sudah di ujung bawah bila panel lebih pendek dari sisa layar; bukan sekadar judul yang sejak awal terlihat.
  const panel = judul.locator("xpath=..");
  await expect
    .poll(
      async () => {
        const y = (await panel.boundingBox())?.y ?? 999;
        const { gulir, ujung } = await k2.evaluate(() => ({
          gulir: window.scrollY,
          ujung: window.scrollY + window.innerHeight >= document.documentElement.scrollHeight - 1,
        }));
        return gulir > 0 && (y <= 24 || ujung);
      },
      { message: "panel tidak digulir ke awal layar di 390 px" },
    )
    .toBe(true);
  expect(await k2.evaluate(() => document.documentElement.scrollWidth), "halaman melebar di 390 px").toBeLessThanOrEqual(390);
  await fotoLayar(k2, "17-persetujuan-ponsel-panel");
  // Negatif: desktop 1440 px, panel di samping daftar: tanpa gulir dan fokus tetap di butir yang diketuk.
  await k2.setViewportSize({ width: 1440, height: 900 });
  await k2.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await butir.click();
  await expect(judul).toBeVisible();
  await expect(butir).toBeFocused();
  await expect(judul).not.toBeFocused();
  expect(await k2.evaluate(() => window.scrollY), "desktop menggulir halaman").toBe(0);
  await fotoLayar(k2, "18-persetujuan-desktop");

  await k2.getByRole("button", { name: "Setujui" }).click();
  await expect(k2.getByText("Centang setelah mencocokkan dengan rekening koran.")).toBeVisible();
  await tangkap(k2, "05-periksa-mutasi");
  await k2.getByLabel(/Saya sudah mencocokkan rekening tujuan/).check();
  await k2.getByRole("button", { name: "Setujui" }).click();
  await expect(k2.getByText(/Mutasi .* disetujui\./)).toBeVisible();
});

test("MB-3: alokasi di atas sisa tagihan ditolak; kurang bayar menandai Dibayar sebagian (AC3, Q2 = b)", async () => {
  await bukaAlokasi();
  // Berita transfer berisi nomor invoice: pencarian terisi otomatis.
  await expect(k1.getByLabel("Cari invoice (nomor atau perusahaan)")).toHaveValue(invA.nomor);
  await k1.getByLabel(`Pilih ${invA.nomor}`).check();
  await k1.getByLabel(`Nominal untuk ${invA.nomor}`).fill(String(invA.total + 1));
  await expect(k1.getByText(`Maksimal sebesar sisa tagihan ${rupiah(invA.total)}.`)).toBeVisible();
  await expect(k1.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" })).toBeDisabled();
  await tangkap(k1, "06-alokasi-melebihi-tagihan");
  await alokasikan(invA.nomor, SEBAGIAN);
  await setujui(`Alokasi.*${invA.nomor}`, /Alokasi .* disetujui\./);
  expect(status(invA.id, "b2b_invoice_state")).toBe("issued");
  await k1.goto(`${E2E.backoffice()}/invoice-korporat/${invA.id}`);
  await expect(k1.getByText("Dibayar sebagian").first()).toBeVisible();
  await tangkap(k1, "07-invoice-dibayar-sebagian");
});

test("MB-4: alokasi ke invoice perusahaan lain wajib dikonfirmasi dan tampil sebagai lintas perusahaan bagi penyetuju (Q5 = A)", async () => {
  await bukaAlokasi();
  await k1.getByLabel("Cari invoice (nomor atau perusahaan)").fill(invB.nomor);
  await k1.getByRole("button", { name: "Cari", exact: true }).click();
  await k1.getByLabel(`Pilih ${invB.nomor}`).check();
  await k1.getByLabel(`Nominal untuk ${invB.nomor}`).fill(String(LINTAS));
  await expect(k1.getByText("Alokasi lintas perusahaan")).toBeVisible();
  await expect(k1.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" })).toBeDisabled();
  await tangkap(k1, "08-alokasi-lintas-perusahaan");
  await alokasikan(invB.nomor, LINTAS, true);
  await k2.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await k2.getByRole("list", { name: "Menunggu persetujuan" }).getByRole("button", { name: new RegExp(invB.nomor) }).click();
  await expect(k2.getByText("Alokasi lintas perusahaan")).toBeVisible();
  await tangkap(k2, "09-periksa-alokasi-lintas");
  await setujui(invB.nomor, /Alokasi .* disetujui\./);
  expect(sql(E2E.dbSuperuser(), "SELECT cross_company_acknowledged::text FROM app.b2b_payment_allocation WHERE b2b_invoice_id = :'id'", { id: invB.id })).toBe("true");
});

test("MB-5: pelunasan membuat invoice Lunas dan pesanan Lunas, menunggu jadwal; sisa mutasi perlu tindak lanjut (AC2, AC4)", async () => {
  // Mutasi sudah membiayai invoice perusahaan B (MB-4): alokasi berikutnya tetap lintas perusahaan dan wajib dikonfirmasi.
  await alokasikan(invA.nomor, invA.total - SEBAGIAN, true);
  await setujui(invA.nomor, /Lunas; pesanan Lunas, menunggu jadwal\./);
  expect(status(invA.id, "b2b_invoice_state")).toBe("paid");
  expect(status(invA.id, "corporate_order_state")).toBe("paid_awaiting_schedule");
  await k1.goto(`${E2E.backoffice()}/mutasi-bank/${idMutasi}`);
  await expect(k1.getByText(`Perlu tindak lanjut: sisa ${rupiah(LEBIH - LINTAS)}`)).toBeVisible();
  await tangkap(k1, "10-detail-mutasi-sisa");
  await k1.goto(`${E2E.backoffice()}/invoice-korporat`);
  const baris = k1.getByRole("row").filter({ hasText: invA.nomor });
  await expect(baris).toContainText("Lunas");
  await expect(baris).toContainText(rupiah(invA.total));
  await tangkap(k1, "11-daftar-invoice-dibayar");
  await k1.goto(`${E2E.backoffice()}/mutasi-bank`);
  await tangkap(k1, "12-daftar-mutasi");
});

test("MB-6: pembalik alokasi invoice Lunas mengembalikan Terbit selama pesanan belum terjadwal, lalu ditolak setelah terjadwal (AC5, Q3 = A)", async () => {
  await k1.goto(`${E2E.backoffice()}/mutasi-bank/${idMutasi}`);
  await expect(k1.getByRole("button", { name: "Balik mutasi" })).toBeDisabled();
  await tombolBalikPelunasan().click();
  await expect(k1.getByText("Invoice ini sudah Lunas")).toBeVisible();
  await k1.getByLabel("Alasan pembalik").selectOption("wrong_amount");
  await tangkap(k1, "13-balik-alokasi");
  await k1.getByRole("button", { name: "Kirim pembalik untuk persetujuan" }).click();
  await expect(k1.getByText("Pembalik tercatat dan menunggu persetujuan Keuangan lain atau Super Admin.")).toBeVisible();
  await setujui(`Pembalik alokasi.*${invA.nomor}`, /kembali Terbit\./);
  expect(status(invA.id, "b2b_invoice_state")).toBe("issued");
  expect(status(invA.id, "corporate_order_state")).toBe("awaiting_payment");

  // Mutasi sudah membiayai invoice perusahaan B (MB-4): alokasi berikutnya tetap lintas perusahaan dan wajib dikonfirmasi.
  await alokasikan(invA.nomor, invA.total - SEBAGIAN, true);
  await setujui(invA.nomor, /Lunas; pesanan Lunas, menunggu jadwal\./);
  jadwalkanPesanan(invA.id);
  await k1.goto(`${E2E.backoffice()}/mutasi-bank/${idMutasi}`);
  await tombolBalikPelunasan().click();
  await k1.getByLabel("Alasan pembalik").selectOption("wrong_invoice");
  await k1.getByRole("button", { name: "Kirim pembalik untuk persetujuan" }).click();
  await expect(k1.getByText("Pembalik tidak dapat dilakukan karena pesanan sudah dijadwalkan atau selesai.")).toBeVisible();
  await tangkap(k1, "14-balik-alokasi-ditolak-terjadwal");
  expect(status(invA.id, "b2b_invoice_state")).toBe("paid");
});

test("MB-7: bukti transfer dibuka lewat URL berumur pendek; sub-peran lain tidak melihat menu dan ditolak API", async () => {
  await k1.goto(`${E2E.backoffice()}/mutasi-bank/${idMutasi}`);
  const popup = k1.waitForEvent("popup");
  await k1.getByRole("button", { name: "Buka bukti" }).click();
  const p = await popup;
  expect(p.url()).not.toContain(E2E.backoffice());
  await p.close();

  await verifikator.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await expect(verifikator.getByRole("link", { name: "Mutasi bank" })).toHaveCount(0);
  await expect(verifikator.getByRole("link", { name: "Persetujuan Keuangan" })).toHaveCount(0);
  await verifikator.goto(`${E2E.backoffice()}/mutasi-bank`);
  await expect(verifikator.getByText("Menu ini hanya untuk sub-peran Keuangan.")).toBeVisible();
  await tangkap(verifikator, "15-akses-ditolak");
  await verifikator.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await expect(verifikator.getByText("Menu ini hanya untuk sub-peran Keuangan.")).toBeVisible();
});

test("MB-8: audit E-08 mutasi dan alokasi (alokasi bertenant), E-05 pembukaan bukti, tanpa nomor rekening lengkap", async () => {
  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await new Promise((r) => setTimeout(r, 1_000));
  }
  expect(sisa).toBe("0");
  const hitung = (q: string, v: Record<string, string>): number => Number(sql(E2E.dbAudit(), q, v));
  expect(
    hitung("SELECT count(*) FROM audit.audit_event WHERE event_code = 'e_08' AND object_id = :'id' AND action_name LIKE 'bank_statement_entry_%'", {
      id: idMutasi,
    }),
  ).toBe(2);
  expect(
    hitung("SELECT count(*) FROM audit.audit_event WHERE event_code = 'e_08' AND action_name = 'b2b_payment_allocation_recorded' AND tenant_id = :'t'", {
      t: b.id,
    }),
  ).toBe(1);
  expect(hitung("SELECT count(*) FROM audit.audit_event WHERE event_code = 'e_05' AND object_type = 'bank_transfer_proof_file'", {})).toBeGreaterThanOrEqual(1);
  const isiAudit = sql(E2E.dbAudit(), "SELECT coalesce(string_agg((to_jsonb(e) - 'prev_hash' - 'event_hash')::text, E'\\n'), '') FROM audit.audit_event e");
  for (const [i, s] of [a.nama, a.nama.toUpperCase(), b.nama, "0000000000"].entries()) {
    expect(isiAudit.includes(s), `nilai ke-${String(i)} muncul di audit`).toBe(false);
  }
});
