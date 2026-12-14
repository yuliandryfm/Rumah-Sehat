// CR-051 P3: uji ujung ke ujung grup peserta web korporat di peramban sungguhan, dari sisi HR (US-1919 AC1-AC10;
// KEPUTUSAN-1424, KEPUTUSAN-1426, KEPUTUSAN-1504).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-grup.spec.ts` (stack sekali pakai yang sama dengan
// korporat-peserta.spec.ts; KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi
// keadaan (dua perusahaan Aktif, peserta dan grup sintetis), mode serial. Semua data sintetis (domain `uji.invalid`,
// nama tanpa orang nyata; ADR-028 Konsekuensi, TD-144). Rahasia uji hanya di memori proses, tidak dicetak.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import {
  LABEL_DOKUMEN,
  aktivasiDariEmail,
  dataPerusahaan,
  daftarPerusahaan,
  masuk,
  masukPertama,
  unggahDokumen,
} from "./lib/alur.ts";
import { bff, rc, tanpaKorelasi } from "./lib/bff.ts";
import { buatAdmin, emailAcak, passwordAcak, uuidv7 } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";

test.describe.configure({ mode: "serial" });

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let halamanA: Page;
let halamanB: Page;

const GRUP = { pusat: "Kantor Pusat Jakarta", shift: "Tim Produksi Shift A" };
let idPusat = "";
let idShift = "";
const ids: Record<string, string> = {};
const PESERTA = [
  { kunci: "agus", nama: "Agus Setiawan Uji" },
  { kunci: "bayu", nama: "Bayu Saputra Uji" },
  { kunci: "citra", nama: "Citra Dewanti Uji" },
  { kunci: "dedi", nama: "Dedi Kurniawan Uji" },
] as const;
let idPesertaB = "";

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Perusahaan Aktif dengan satu HR yang sudah masuk (persiapan, bukan skenario; alurnya diuji di korporat-cr021). */
async function perusahaanAktif(browser: Browser, verifikator: Page, huruf: string): Promise<Page> {
  const data = dataPerusahaan(huruf);
  const hr = akunBaru(data.emailHr, passwordAcak());
  const p = await konteksBaru(browser, true);
  await p.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p, data);
  await aktivasiDariEmail(p, hr, emailTerpakai);
  await masukPertama(p, E2E.korporat(), hr);
  await p.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(p, label, 70 + i * 35);
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await verifikator.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  await verifikator.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(verifikator.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
  return p;
}

async function tambahPeserta(p: Page, nama: string, kunci: string, groupIds: string[] = []): Promise<string> {
  const id = uuidv7();
  const r = await bff(p, "POST", "/v1/corporate/participants", {
    corporate_participant_id: id,
    full_name: nama,
    email: emailAcak(`grup-${kunci}`),
    birth_date: "1990-05-17",
    ...(groupIds.length > 0 ? { group_ids: groupIds } : {}),
  });
  expect(r.status, r.teks).toBe(201);
  return id;
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  const verifikator = await buatAdmin("verifikator-grup", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  halamanA = await perusahaanAktif(browser, vp, "T");
  halamanB = await perusahaanAktif(browser, vp, "U");
  for (const x of PESERTA) ids[x.kunci] = await tambahPeserta(halamanA, x.nama, x.kunci);
  idPesertaB = await tambahPeserta(halamanB, "Peserta Perusahaan Lain Uji", "lain");
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

/** Cuplikan layar untuk tinjauan visual; hanya bila E2E_CUPLIKAN_GRUP diisi (direktori lokal, data sintetis). */
async function foto(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_GRUP"];
  if (dir === undefined || dir === "") return;
  // Di dalam image Playwright `system-ui` jatuh ke font tanpa huruf tebal; khusus cuplikan, pakai Liberation Sans (Arial setara).
  await p.addStyleTag({ content: '*{font-family:"Liberation Sans",Arial,sans-serif !important}' });
  await p.screenshot({ path: `${dir}/${nama}.png` });
}

const tabelGrup = (p: Page) => p.getByRole("table", { name: "Grup peserta perusahaan Anda, urut nama" });
const tabelPeserta = (p: Page) => p.getByRole("table", { name: /urut nama$/ });

test("GR-1: tab Grup di menu Peserta (tanpa menu samping baru); daftar kosong 'Belum ada grup'; buat grup membawa ke detail (US-1919 AC1, AC2)", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta`);
  const menu = halamanA.getByRole("navigation", { name: "Menu" });
  await expect(menu.getByRole("link")).toHaveText(["Beranda", "Pesanan", "Peserta", "Tagihan", "Tim HR", "Profil perusahaan"]);
  await halamanA.getByRole("navigation", { name: "Bagian Peserta" }).getByRole("link", { name: "Grup" }).click();
  await halamanA.waitForURL(/\/peserta\/grup$/);
  await expect(menu.getByRole("link", { name: "Peserta" })).toHaveAttribute("aria-current", "page");
  await expect(halamanA.getByRole("region", { name: "Belum ada grup" })).toBeVisible();
  await foto(halamanA, "a2-daftar-grup-kosong");
  await halamanA.getByRole("button", { name: "Buat grup" }).click();
  const dialog = halamanA.getByRole("dialog", { name: "Buat grup" });
  await foto(halamanA, "b1-buat-grup");
  // Nama kosong ditolak di layar, tanpa permintaan.
  await dialog.getByRole("button", { name: "Buat grup" }).click();
  await expect(dialog.getByText("Nama grup wajib diisi")).toBeVisible();
  await dialog.getByLabel("Nama grup").fill(` ${GRUP.pusat} `);
  await dialog.getByRole("button", { name: "Buat grup" }).click();
  await halamanA.waitForURL(/\/peserta\/grup\/[0-9a-f-]{36}$/);
  idPusat = halamanA.url().split("/").pop() ?? "";
  // ID grup dibuat klien sebagai UUIDv7 (idempotensi, KU-05).
  expect(idPusat).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  await expect(halamanA.getByRole("heading", { level: 1 })).toHaveText(GRUP.pusat);
  await expect(halamanA.getByRole("region", { name: "Grup ini belum punya anggota" })).toBeVisible();
  const jejak = halamanA.getByRole("navigation", { name: "Lokasi halaman" }).getByRole("listitem");
  await expect(jejak).toHaveText(["Peserta", "Grup", GRUP.pusat]);
});

test("GR-2: negatif nama grup: sama tanpa beda huruf (409 3128) ditolak di isian; ganti nama berhasil; versi basi (409 3129) ditolak dan 'Muat ulang' memuat nama terbaru (AC3, AC4)", async () => {
  // Grup kedua lewat API; nama sama dengan huruf berbeda ditolak.
  idShift = uuidv7();
  const buat = await bff(halamanA, "POST", "/v1/corporate/participant-groups", { corporate_participant_group_id: idShift, name: GRUP.shift });
  expect(buat.status).toBe(201);
  await halamanA.goto(`${E2E.korporat()}/peserta/grup`);
  await expect(tabelGrup(halamanA).getByRole("row")).toHaveCount(3);
  await halamanA.getByRole("button", { name: "Buat grup" }).click();
  const dialog = halamanA.getByRole("dialog", { name: "Buat grup" });
  await dialog.getByLabel("Nama grup").fill(GRUP.pusat.toUpperCase());
  const jawab = halamanA.waitForResponse((r) => r.request().method() === "POST" && r.url().endsWith("/bff/v1/corporate/participant-groups"));
  await dialog.getByRole("button", { name: "Buat grup" }).click();
  const r = await jawab;
  expect(r.status()).toBe(409);
  expect(rc(await r.text())).toBe(RC.grupNamaDuplikat);
  await expect(dialog.getByLabel("Nama grup")).toHaveAttribute("aria-invalid", "true");
  await foto(halamanA, "b2-nama-kembar-3128");
  await halamanA.keyboard.press("Escape");
  await expect(tabelGrup(halamanA).getByRole("row")).toHaveCount(3);
  await foto(halamanA, "a1-daftar-grup");

  // Ganti nama berhasil.
  await halamanA.goto(`${E2E.korporat()}/peserta/grup/${idShift}`);
  await halamanA.getByRole("button", { name: "Ganti nama" }).click();
  const ganti = halamanA.getByRole("dialog", { name: "Ganti nama grup" });
  await expect(ganti.getByLabel("Nama grup")).toHaveValue(GRUP.shift);
  await ganti.getByLabel("Nama grup").fill("Tim Produksi Shift B");
  await ganti.getByRole("button", { name: "Simpan" }).click();
  await expect(halamanA.getByRole("heading", { level: 1 })).toHaveText("Tim Produksi Shift B");
  await expect(halamanA.getByText("Nama grup disimpan.")).toBeVisible();

  // Versi basi: HR lain mengganti nama lebih dulu.
  await halamanA.getByRole("button", { name: "Ganti nama" }).click();
  const basi = halamanA.getByRole("dialog", { name: "Ganti nama grup" });
  const sekarang = JSON.parse((await bff(halamanA, "GET", `/v1/corporate/participant-groups/${idShift}`)).teks) as { data: { version: number } };
  const lain = await bff(halamanA, "PUT", `/v1/corporate/participant-groups/${idShift}`, { version: sekarang.data.version, name: GRUP.shift });
  expect(lain.status).toBe(200);
  await basi.getByLabel("Nama grup").fill("Tim Produksi Shift C");
  await basi.getByRole("button", { name: "Simpan" }).click();
  await expect(basi.getByRole("status").filter({ hasText: "Grup sudah diubah HR lain" })).toContainText("Nama grup berubah sejak Anda membukanya. Muat ulang untuk melihat nama terbaru, lalu ulangi perubahan Anda.");
  await expect(basi.getByRole("button", { name: "Simpan" })).toBeDisabled();
  await foto(halamanA, "b3-versi-basi-3129");
  await basi.getByRole("button", { name: "Muat ulang" }).click();
  await expect(halamanA.getByRole("heading", { level: 1 })).toHaveText(GRUP.shift);
  const sesudah = await bff(halamanA, "GET", `/v1/corporate/participant-groups/${idShift}`);
  expect(sesudah.teks).not.toContain("Shift C");
});

test("GR-3: tambah anggota: cari dan pilih banyak; yang sudah anggota 'Sudah di grup ini' dan tidak dapat dipilih; peserta boleh di beberapa grup; daftar anggota menaut ke detail peserta (AC5, AC8)", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta/grup/${idPusat}`);
  await halamanA.getByRole("button", { name: "Tambah anggota" }).first().click();
  const dialog = halamanA.getByRole("dialog", { name: `Tambah anggota ke ${GRUP.pusat}` });
  await dialog.getByRole("checkbox", { name: /Agus Setiawan Uji/ }).check();
  await dialog.getByRole("checkbox", { name: /Bayu Saputra Uji/ }).check();
  // Pilihan bertahan antar pencarian.
  await dialog.getByRole("searchbox", { name: "Cari peserta" }).fill("citra");
  await expect(dialog.getByRole("checkbox")).toHaveCount(1);
  await dialog.getByRole("checkbox", { name: /Citra Dewanti Uji/ }).check();
  await expect(dialog.getByRole("button", { name: "Tambahkan 3 peserta" })).toBeEnabled();
  await dialog.getByRole("button", { name: "Tambahkan 3 peserta" }).click();
  await expect(halamanA.getByText("3 peserta ditambahkan ke grup.")).toBeVisible();
  const tabel = halamanA.getByRole("table", { name: `Anggota grup ${GRUP.pusat}, urut nama` });
  await expect(tabel.getByRole("row")).toHaveCount(4);
  await expect(halamanA.getByText(/3 anggota · Terakhir diubah/)).toBeVisible();
  await foto(halamanA, "c1-detail-grup");
  await expect(tabel.getByRole("link", { name: PESERTA[0].nama })).toHaveAttribute("href", `/peserta/${ids["agus"] ?? ""}`);

  // Dialog dibuka lagi: semuanya sudah anggota dan terkunci.
  await halamanA.getByRole("button", { name: "Tambah anggota" }).click();
  const lagi = halamanA.getByRole("dialog", { name: `Tambah anggota ke ${GRUP.pusat}` });
  const agus = lagi.getByRole("checkbox", { name: /Agus Setiawan Uji/ });
  await expect(agus).toBeDisabled();
  await expect(agus).toBeChecked();
  await expect(lagi.getByText("Sudah di grup ini", { exact: true })).toHaveCount(3);
  await expect(lagi.getByRole("button", { name: "Tambahkan peserta" })).toBeDisabled();
  await foto(halamanA, "c2-tambah-anggota");
  await halamanA.keyboard.press("Escape");

  // Peserta yang sama masuk grup kedua (banyak ke banyak, KEPUTUSAN-1412) lewat API; kolom "Juga di grup" tampil.
  const t = await bff(halamanA, "POST", `/v1/corporate/participant-groups/${idShift}/members`, { corporate_participant_ids: [ids["agus"]] });
  expect(t.status).toBe(200);
  await halamanA.reload();
  await expect(tabel.getByRole("row").filter({ hasText: PESERTA[0].nama })).toContainText(GRUP.shift);
});

test("GR-4: daftar Peserta: kolom Grup, saringan grup dan 'Tanpa grup', panel Grup; pembuatan peserta dengan grup (AC5, CR-051 P3)", async () => {
  await halamanA.setViewportSize({ width: 1440, height: 900 });
  await halamanA.goto(`${E2E.korporat()}/peserta`);
  const tabel = tabelPeserta(halamanA);
  await expect(tabel.getByRole("row").filter({ hasText: PESERTA[0].nama })).toContainText(GRUP.pusat);
  await expect(tabel.getByRole("row").filter({ hasText: PESERTA[0].nama })).toContainText(GRUP.shift);
  await expect(tabel.getByRole("row").filter({ hasText: "Dedi Kurniawan Uji" })).toContainText("Tidak ada grup");
  // Tautan impor CSV (CR-051 P5, US-1907; alurnya diuji korporat-impor.spec.ts).
  await expect(halamanA.getByRole("link", { name: "Impor dari berkas" })).toHaveAttribute("href", "/peserta/impor");
  // Saringan lewat dropdown.
  await halamanA.getByLabel("Grup:").click();
  await halamanA.getByRole("option", { name: GRUP.shift }).click();
  await expect(tabel.getByRole("row")).toHaveCount(2);
  await expect(tabel).toContainText(PESERTA[0].nama);
  await expect(halamanA.getByText(`Grup: ${GRUP.shift}`)).toBeVisible();
  await foto(halamanA, "e2-peserta-saringan-grup");
  // Saringan lewat panel kiri.
  const panel = halamanA.getByRole("navigation", { name: "Grup" });
  await panel.getByRole("button", { name: new RegExp(GRUP.pusat) }).click();
  await expect(tabel.getByRole("row")).toHaveCount(4);
  await panel.getByRole("button", { name: /Tanpa grup/ }).click();
  await expect(tabel.getByRole("row")).toHaveCount(2);
  await expect(tabel).toContainText("Dedi Kurniawan Uji");
  await halamanA.getByRole("button", { name: "Hapus saringan grup" }).click();
  await expect(tabel.getByRole("row")).toHaveCount(5);
  await foto(halamanA, "e1-peserta-kolom-grup");
  // Di bawah 1200 px panel tersembunyi, dropdown tetap.
  await halamanA.setViewportSize({ width: 1100, height: 900 });
  await expect(panel).toBeHidden();
  await expect(halamanA.getByLabel("Grup:")).toBeVisible();
  await halamanA.setViewportSize({ width: 1440, height: 900 });

  // Buat peserta dengan pemilih grup.
  await halamanA.goto(`${E2E.korporat()}/peserta/tambah`);
  await halamanA.getByLabel("Nama lengkap").fill("Eka Wijayanti Uji");
  await halamanA.getByLabel("Email", { exact: true }).fill(emailAcak("grup-eka"));
  const kelompok = halamanA.getByRole("group", { name: "Tanggal lahir" });
  await kelompok.getByLabel("Tanggal", { exact: true }).fill("4");
  await kelompok.getByLabel("Bulan", { exact: true }).click();
  await halamanA.getByRole("option", { name: "Maret" }).click();
  await kelompok.getByLabel("Tahun", { exact: true }).fill(String(1988));
  await halamanA.getByRole("button", { name: "Pilih grup" }).click();
  await halamanA.getByRole("checkbox", { name: new RegExp(GRUP.shift) }).check();
  await expect(halamanA.getByRole("button", { name: `Lepas grup ${GRUP.shift}` })).toBeVisible();
  await foto(halamanA, "f2-form-peserta-pilih-grup");
  // Escape menutup popover dan fokus kembali ke pemicu.
  await halamanA.keyboard.press("Escape");
  await expect(halamanA.getByRole("group", { name: "Pilihan grup" })).toHaveCount(0);
  await expect(halamanA.getByRole("button", { name: "Pilih grup" })).toBeFocused();
  await halamanA.getByRole("button", { name: "Simpan peserta" }).click();
  const pesan = halamanA.getByRole("status").filter({ hasText: "Peserta disimpan" });
  const tautan = pesan.getByRole("link", { name: /Lihat data Eka Wijayanti Uji/ });
  ids["eka"] = ((await tautan.getAttribute("href")) ?? "").split("/").pop() ?? "";
  await tautan.click();
  await expect(halamanA.getByRole("link", { name: GRUP.shift })).toHaveAttribute("href", `/peserta/grup/${idShift}`);
});

test("GR-5: detail peserta: grup diubah lewat formulir ubah (tambah dan lepas), tersimpan di keanggotaan grup (AC5, AC6)", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta/${ids["eka"] ?? ""}`);
  await halamanA.getByRole("button", { name: "Ubah data" }).click();
  await halamanA.getByRole("button", { name: `Lepas grup ${GRUP.shift}` }).click();
  await halamanA.getByRole("button", { name: "Pilih grup" }).click();
  await halamanA.getByRole("checkbox", { name: new RegExp(GRUP.pusat) }).check();
  await halamanA.keyboard.press("Escape");
  await halamanA.getByRole("button", { name: "Simpan perubahan" }).click();
  await expect(halamanA.getByText("Perubahan data peserta disimpan.")).toBeVisible();
  await expect(halamanA.getByRole("link", { name: GRUP.pusat })).toBeVisible();
  await expect(halamanA.getByRole("link", { name: GRUP.shift })).toHaveCount(0);
  const anggota = await bff(halamanA, "GET", `/v1/corporate/participant-groups/${idPusat}/members?limit=100`);
  expect(anggota.teks).toContain("Eka Wijayanti Uji");
  const shift = await bff(halamanA, "GET", `/v1/corporate/participant-groups/${idShift}/members?limit=100`);
  expect(shift.teks).not.toContain("Eka Wijayanti Uji");
});

test("GR-6: keluarkan anggota dengan konfirmasi: peserta tetap ada di daftar dan di grup lain (AC6)", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta/grup/${idPusat}`);
  const tabel = halamanA.getByRole("table", { name: `Anggota grup ${GRUP.pusat}, urut nama` });
  await expect(tabel.getByRole("row")).toHaveCount(5);
  await tabel.getByRole("checkbox", { name: `Pilih ${PESERTA[0].nama}` }).check();
  await tabel.getByRole("checkbox", { name: `Pilih ${PESERTA[1].nama}` }).check();
  await expect(halamanA.getByText("2 anggota dipilih")).toBeVisible();
  await foto(halamanA, "c3-anggota-dipilih");
  await halamanA.getByRole("button", { name: "Keluarkan dari grup" }).click();
  const dialog = halamanA.getByRole("alertdialog", { name: `Keluarkan 2 anggota dari ${GRUP.pusat}?` });
  await expect(dialog).toContainText("tetap ada di daftar Peserta dan di grup lain");
  await foto(halamanA, "c3o-keluarkan-anggota");
  await dialog.getByRole("button", { name: "Keluarkan 2 anggota" }).click();
  await expect(halamanA.getByText(/2 anggota dikeluarkan dari grup/)).toBeVisible();
  await expect(tabel.getByRole("row")).toHaveCount(3);
  await expect(tabel).not.toContainText(PESERTA[0].nama);
  // Peserta tetap ada dan masih di grup lain.
  await halamanA.goto(`${E2E.korporat()}/peserta/${ids["agus"] ?? ""}`);
  await expect(halamanA.getByRole("heading", { level: 1 })).toHaveText(PESERTA[0].nama);
  await expect(halamanA.getByRole("link", { name: GRUP.shift })).toBeVisible();
  await expect(halamanA.getByRole("link", { name: GRUP.pusat })).toHaveCount(0);
});

test("GR-7: negatif isolasi: HR perusahaan lain mendapat 'Data tidak ditemukan' di UI dan 404 yang sama dengan ID acak di API untuk lihat, ganti nama, hapus, anggota; peserta lintas perusahaan ditolak (AC9)", async () => {
  await halamanB.goto(`${E2E.korporat()}/peserta/grup/${idPusat}`);
  await expect(halamanB.getByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeVisible();
  await expect(halamanB.locator("body")).not.toContainText(GRUP.pusat);
  await expect(halamanB.locator("body")).not.toContainText(PESERTA[1].nama);
  await foto(halamanB, "g-lintas-perusahaan-tidak-ditemukan");
  // Setiap permintaan atas grup perusahaan lain harus tak terbedakan dari permintaan atas ID acak: status dan seluruh badan
  // (tanpa ID korelasi) sama, jadi tidak ada petunjuk bahwa grup itu ada.
  const bandingkan = async (metode: "GET" | "POST" | "PUT", akhir: string, body?: unknown) => {
    const asli = await bff(halamanB, metode, `/v1/corporate/participant-groups/${idPusat}${akhir}`, body);
    const acak = await bff(halamanB, metode, `/v1/corporate/participant-groups/${uuidv7()}${akhir}`, body);
    expect(asli.status, `${metode} ${akhir}`).toBe(404);
    expect(acak.status, `${metode} ${akhir} acak`).toBe(404);
    expect(tanpaKorelasi(asli.teks), `${metode} ${akhir}`).toBe(tanpaKorelasi(acak.teks));
    expect(rc(asli.teks)).toBe(rc(acak.teks));
    expect(asli.teks).not.toContain(GRUP.pusat);
    expect(asli.teks).not.toContain(PESERTA[1].nama);
  };
  await bandingkan("GET", "");
  await bandingkan("GET", "/members");
  await bandingkan("PUT", "", { version: 1, name: "Penyusup" });
  await bandingkan("POST", "/delete", { delete_reason: "Uji isolasi" });
  await bandingkan("POST", "/members", { corporate_participant_ids: [idPesertaB] });
  await bandingkan("POST", "/members/remove", { corporate_participant_ids: [idPesertaB] });
  // Peserta sendiri ke grup perusahaan lain, dan peserta perusahaan lain ke grup sendiri: 404 tanpa efek.
  const kePusat = await bff(halamanB, "POST", `/v1/corporate/participant-groups/${idPusat}/members`, { corporate_participant_ids: [idPesertaB] });
  expect(kePusat.status).toBe(404);
  const buatB = uuidv7();
  const grupB = await bff(halamanB, "POST", "/v1/corporate/participant-groups", { corporate_participant_group_id: buatB, name: GRUP.pusat });
  // Nama yang sama dengan grup perusahaan lain bukan ganda (keunikan per perusahaan).
  expect(grupB.status).toBe(201);
  const lintas = await bff(halamanA, "POST", `/v1/corporate/participant-groups/${idPusat}/members`, { corporate_participant_ids: [idPesertaB] });
  expect(lintas.status).toBe(404);
  const lintasKeB = await bff(halamanA, "POST", `/v1/corporate/participants`, {
    corporate_participant_id: uuidv7(),
    full_name: "Peserta Salah Grup Uji",
    email: emailAcak("grup-salah"),
    birth_date: "1990-01-01",
    group_ids: [buatB],
  });
  expect(lintasKeB.status).toBe(404);
  // Di UI: pemilih grup HR A tidak menawarkan grup perusahaan B, dan daftar grup B tidak memuat grup A.
  await halamanA.goto(`${E2E.korporat()}/peserta/tambah`);
  await halamanA.getByRole("button", { name: "Pilih grup" }).click();
  await expect(halamanA.getByRole("checkbox", { name: new RegExp(GRUP.pusat) })).toHaveCount(1);
  const daftarB = await bff(halamanB, "GET", "/v1/corporate/participant-groups");
  expect(daftarB.teks).not.toContain(idPusat);
  const anggotaA = await bff(halamanA, "GET", `/v1/corporate/participant-groups/${idPusat}/members?limit=100`);
  expect(anggotaA.teks).not.toContain("Peserta Perusahaan Lain Uji");
});

test("GR-8: hapus grup dengan alasan wajib: alasan kosong ditolak; sesudah dihapus grup hilang dari daftar, pesertanya tetap ada (AC7, KEPUTUSAN-1426)", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta/grup/${idShift}`);
  const pemicu = halamanA.getByRole("button", { name: "Hapus grup" });
  await pemicu.click();
  const dialog = halamanA.getByRole("alertdialog", { name: `Hapus grup ${GRUP.shift}?` });
  await expect(dialog).toContainText("tidak ikut terhapus");
  await expect(dialog).toContainText("Pesanan yang sudah dikonfirmasi tidak berubah.");
  const alasan = dialog.getByLabel("Alasan penghapusan");
  await expect(alasan).toBeFocused();
  await dialog.getByRole("button", { name: "Hapus grup" }).click();
  await expect(dialog.getByText("Alasan hapus wajib diisi")).toBeVisible();
  await foto(halamanA, "d-hapus-grup");
  await halamanA.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(pemicu).toBeFocused();
  await pemicu.click();
  await alasan.fill("Grup digabung ke Kantor Pusat Jakarta");
  await dialog.getByRole("button", { name: "Hapus grup" }).click();
  await halamanA.waitForURL(/\/peserta\/grup\?dihapus=1$/);
  await expect(halamanA.getByRole("status").filter({ hasText: "Grup dihapus" })).toBeVisible();
  await expect(tabelGrup(halamanA)).not.toContainText(GRUP.shift);
  await expect(tabelGrup(halamanA)).toContainText(GRUP.pusat);
  const r = await bff(halamanA, "GET", `/v1/corporate/participant-groups/${idShift}`);
  expect(r.status).toBe(404);
  // Peserta tetap ada (hanya keanggotaan grup yang berakhir).
  await halamanA.goto(`${E2E.korporat()}/peserta`);
  await expect(tabelPeserta(halamanA)).toContainText(PESERTA[0].nama);
  await expect(tabelPeserta(halamanA).getByRole("row").filter({ hasText: PESERTA[0].nama })).not.toContainText(GRUP.shift);
});

test("GR-9: tambah anggota saat semua peserta sudah di grup: keadaan kosong dengan tautan 'Tambah peserta baru' (AC5)", async () => {
  const semua = uuidv7();
  const buat = await bff(halamanA, "POST", "/v1/corporate/participant-groups", { corporate_participant_group_id: semua, name: "Seluruh Karyawan" });
  expect(buat.status).toBe(201);
  const daftar = await bff(halamanA, "GET", "/v1/corporate/participants?limit=100");
  const idSemua = (JSON.parse(daftar.teks) as { data: { items: { corporate_participant_id: string }[] } }).data.items.map((p) => p.corporate_participant_id);
  const tambah = await bff(halamanA, "POST", `/v1/corporate/participant-groups/${semua}/members`, { corporate_participant_ids: idSemua });
  expect(tambah.status).toBe(200);
  await halamanA.goto(`${E2E.korporat()}/peserta/grup/${semua}`);
  await halamanA.getByRole("button", { name: "Tambah anggota" }).first().click();
  const dialog = halamanA.getByRole("dialog", { name: "Tambah anggota ke Seluruh Karyawan" });
  await expect(dialog.getByText("Semua peserta perusahaan sudah ada di grup ini.")).toBeVisible();
  await expect(dialog.getByRole("link", { name: "Tambah peserta baru" })).toHaveAttribute("href", "/peserta/tambah");
  await expect(dialog.getByRole("button", { name: "Tambahkan peserta" })).toBeDisabled();
  await foto(halamanA, "c2b-tambah-anggota-semua-sudah-ada");
});
