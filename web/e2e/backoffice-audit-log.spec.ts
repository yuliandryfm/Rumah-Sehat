// US-1502 (Halaman Audit Log) dan US-1503 (Export audit log), BR-080, ADR-005, ADR-009 (T1): uji ujung ke ujung di
// peramban sungguhan dengan backend, relay audit, dan database audit sungguhan (bukan respons tiruan).
//
//   AL-1  US-1502 AC3: Layanan Pelanggan tidak melihat menu Audit log, layar menolak, dan API menjawab 403 untuk daftar,
//         detail, ekspor, dan hak ekspor.
//   AL-2  US-1502 AC1: Auditor membuka Audit log dari menu; hasil urut terbaru (urutan `seq` database audit); filter
//         aktor, peran, jenis event, jenis dan ID objek, hasil, rentang waktu, dan alamat IP mempersempit hasil sesuai
//         database; filter tidak cocok menampilkan "Tidak ada event"; isian salah ditolak di layar tanpa permintaan.
//   AL-3  US-1502 AC1: berhalaman 20 per halaman; "Muat lebih banyak" menambah halaman berikutnya tanpa duplikat sampai
//         seluruh hasil database tampil.
//   AL-4  US-1502 AC2: detail event E-11 (Super Admin memberi sub-peran Verifikator dengan NIK staf lewat layar Kelola
//         admin) memuat field PRD §7.2; NIK staf tidak pernah tampil (PRD §7.3: `staff_nik` hanya nama field di "Field
//         berubah", tanpa nilai).
//   AL-5  US-1502 AC1 + US-1503 AC2: Super Admin dapat membuka Audit log tetapi tidak melihat tombol Ekspor CSV, dan API
//         ekspor menolaknya 403 tanpa event E-12; tanpa pesan "Hak ekspor belum dapat diperiksa" (TD-650) dan tabel
//         selebar area konten saat detail tertutup (TD-651).
//   AL-6  US-1503 AC1: Auditor mengekspor hasil filter; CSV berisi tepat baris hasil filter (sama dengan database) tanpa
//         NIK staf; event E-12 (aktor Auditor, filter, jumlah baris) tercatat di database audit.
//   AL-7  TD-2542: di ponsel 390 px sepuluh isian filter terlipat di balik tombol Filter yang meringkas filter yang
//         diterapkan; desktop tetap terbuka; isian salah membuka lagi panel filter (negatif).
//   AL-8  TD-2621 + TD-2620: ringkasan filter waktu di tombol Filter memakai format tanggal Back Office (bukan
//         `YYYY-MM-DD HH:mm`); di 390 px panel Detail event yang turun ke bawah tabel digulir ke layar dan judulnya
//         menerima fokus; di desktop panel di samping tabel tanpa gulir dan fokus tetap di tombol Lihat (negatif).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-audit-log.spec.ts` (stack sekali pakai; KEPUTUSAN-816,
// KEPUTUSAN-820), bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi keadaan, mode serial. Data
// sintetis; NIK staf sintetis hanya di memori proses test. Cuplikan layar opsional: E2E_CUPLIKAN=<direktori lokal>.

import { randomInt } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Page, type Response } from "@playwright/test";
import { bacaItems } from "../packages/api-client/src/amplop.ts";
import { jeda, masuk } from "./lib/alur.ts";
import { sqlAudit, tungguRelayAudit } from "./lib/audit.ts";
import { bff } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
/** NIK staf sintetis 16 digit (awalan 99 seperti `synthetic_nik` test Rust); tidak pernah dicetak. */
const NIK_STAF = `99${String(randomInt(0, 10 ** 8)).padStart(8, "0")}${String(randomInt(0, 10 ** 6)).padStart(6, "0")}`;
/** Jumlah pertukaran sub-peran akun sasaran: tiap pertukaran = cabut + beri (2 event E-11), lebih dari satu halaman. */
const PERTUKARAN = 11;

interface Admin {
  readonly akun: Awaited<ReturnType<typeof buatAdmin>>["akun"];
  readonly accountId: string;
}

let auditor: Admin;
let superAdmin: Admin;
let cs: Admin;
let calon: Admin;
let sasaran: Admin;
let pAuditor: Page;
let pSuper: Page;
let pCs: Page;

interface ItemApi {
  readonly event_id: string;
  readonly event_code: string;
  readonly actor_account_id?: string | null;
  readonly actor_roles: readonly string[];
  readonly object_type: string;
  readonly object_id?: string | null;
  readonly outcome: string;
  readonly source_ip?: string | null;
}

async function halamanBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

/** Waktu lokal WIB `YYYY-MM-DDTHH:mm` (isian datetime-local) dari selisih menit terhadap sekarang. */
function wib(selisihMenit: number): string {
  return new Date(Date.now() + selisihMenit * 60_000 + 7 * 3_600_000).toISOString().slice(0, 16);
}

/** Menunggu jawaban daftar audit-events BFF berikutnya (halaman pertama atau lanjutan). */
function tungguDaftar(p: Page, lanjutan = false): Promise<Response> {
  return p.waitForResponse(
    (r) =>
      r.request().method() === "GET" &&
      new URL(r.url()).pathname === "/bff/backoffice/v1/audit-events" &&
      new URL(r.url()).searchParams.has("cursor") === lanjutan,
  );
}

async function itemDari(r: Response): Promise<ItemApi[]> {
  expect(r.status()).toBe(200);
  return [...bacaItems(await r.json())] as ItemApi[];
}

function isian(p: Page, label: string) {
  return p.getByRole("group", { name: "Saring audit log" }).getByLabel(label, { exact: true });
}

/** Mengisi filter (label → nilai) lalu menekan Cari; mengembalikan item halaman pertama dari jawaban API. */
async function cari(p: Page, filter: Record<string, string>): Promise<ItemApi[]> {
  // Atur ulang memuat daftar tanpa filter; jawabannya ditunggu dulu agar tidak tertukar dengan jawaban pencarian.
  const kosong = tungguDaftar(p);
  await p.getByRole("button", { name: "Atur ulang" }).click();
  await kosong;
  for (const [label, nilai] of Object.entries(filter)) {
    const el = isian(p, label);
    if ((await el.evaluate((e) => e.tagName)) === "SELECT") await el.selectOption(nilai);
    else await el.fill(nilai);
  }
  const jawaban = tungguDaftar(p);
  await p.getByRole("button", { name: "Cari", exact: true }).click();
  return itemDari(await jawaban);
}

/** ID event database audit untuk objek akun `idObjek` (opsional jenis event), urut terbaru (`seq` menurun). */
function idEventObjek(idObjek: string, kode?: string): string[] {
  const hasil = sqlAudit(
    `SELECT coalesce(string_agg(event_id::text, ',' ORDER BY seq DESC), '') FROM audit.audit_event
      WHERE object_type = 'account' AND object_id = :'objek' ${kode === undefined ? "" : "AND event_code = :'kode'"}`,
    kode === undefined ? { objek: idObjek } : { objek: idObjek, kode },
  );
  return hasil === "" ? [] : hasil.split(",");
}

function barisTabel(p: Page) {
  return p.getByRole("table", { name: "Audit log, terbaru lebih dulu" }).locator("tbody tr");
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  [auditor, superAdmin, cs, calon, sasaran] = [
    await buatAdmin("auditor-log", ["auditor"]),
    await buatAdmin("super-log", ["super_admin"]),
    await buatAdmin("cs-log", ["customer_service"]),
    await buatAdmin("calon-verifikator", ["content"]),
    await buatAdmin("sasaran-log", ["content"]),
  ];
  pAuditor = await halamanBaru(browser);
  await masuk(pAuditor, E2E.backoffice(), auditor.akun);
  pSuper = await halamanBaru(browser);
  await masuk(pSuper, E2E.backoffice(), superAdmin.akun);
  pCs = await halamanBaru(browser);
  await masuk(pCs, E2E.backoffice(), cs.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("AL-1: selain Auditor dan Super Admin tidak dapat membuka Audit log; API menolak 403 (US-1502 AC3)", async () => {
  // CR-063 (TD-1043): menu per aplikasi; Audit log milik aplikasi Umum, Keluhan milik Aplikasi Pasien.
  await pCs.goto(`${E2E.backoffice()}/aplikasi/pasien`);
  const menu = pCs.getByRole("navigation", { name: "Menu" });
  await expect(menu.getByRole("link", { name: /^Keluhan pasien/ })).toBeVisible();
  // Menu aplikasi Umum (pemilik Audit log) juga tanpa Audit log bagi Layanan Pelanggan.
  await pCs.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await expect(pCs.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(menu.getByRole("link", { name: "Audit log" })).toHaveCount(0);

  await pCs.goto(`${E2E.backoffice()}/audit-log`);
  await expect(pCs.getByText("Akun Anda bukan Auditor atau Super Admin, jadi tidak dapat membuka Audit Log.")).toBeVisible();
  await expect(pCs.getByRole("table")).toHaveCount(0);
  await expect(pCs.getByRole("button", { name: "Ekspor CSV" })).toHaveCount(0);
  await cuplik(pCs, "audit-log-tanpa-akses");

  const idSembarang = sqlAudit("SELECT event_id::text FROM audit.audit_event ORDER BY seq DESC LIMIT 1");
  for (const jalur of [
    "/backoffice/v1/audit-events",
    `/backoffice/v1/audit-events/${idSembarang}`,
    "/backoffice/v1/audit-sync-status",
    "/backoffice/v1/audit-export",
    "/backoffice/v1/audit-export/access",
  ]) {
    expect((await bff(pCs, "GET", jalur)).status, jalur).toBe(403);
  }
});

test("Kelola admin: Super Admin memberi sub-peran Verifikator dengan NIK staf dan menukar sub-peran akun sasaran", async () => {
  test.setTimeout(240_000);
  await pSuper.goto(`${E2E.backoffice()}/kelola-admin`);
  const baris = pSuper.getByRole("row").filter({ hasText: calon.akun.email });
  await baris.getByRole("button", { name: /^Ubah sub-peran/ }).click();
  const form = baris.getByRole("form");
  await form.getByLabel("Konten").uncheck();
  await form.getByLabel("Verifikator").check();
  await form.getByLabel("NIK staf (16 digit)").fill(NIK_STAF);
  await form.getByRole("button", { name: "Simpan" }).click();
  await expect(pSuper.getByText(/^Sub-peran .* diperbarui\.$/)).toBeVisible();
  await expect(pSuper.getByRole("row").filter({ hasText: calon.akun.email })).toContainText("Verifikator");

  // Akun sasaran: 11 pertukaran Konten <-> Keuangan lewat BFF (cookie sesi + CSRF, seperti layar) = 22 event E-11.
  for (let i = 0; i < PERTUKARAN; i++) {
    const r = await bff(pSuper, "PUT", `/backoffice/v1/admin-accounts/${sasaran.accountId}/sub-roles`, {
      sub_roles: [i % 2 === 0 ? "finance" : "content"],
    });
    expect(r.status, `pertukaran ke-${String(i + 1)}`).toBe(200);
  }
  await tungguRelayAudit();
  expect(idEventObjek(sasaran.accountId, "e_11").length).toBe(PERTUKARAN * 2);
});

test("AL-2: Auditor mencari dan memfilter; hasil urut terbaru dan sesuai database audit (US-1502 AC1)", async () => {
  test.setTimeout(240_000);
  const awal = tungguDaftar(pAuditor);
  await pAuditor.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await pAuditor.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: "Audit log" }).click();
  await expect(pAuditor.getByRole("heading", { level: 1, name: "Audit log" })).toBeVisible();
  const pertama = await itemDari(await awal);
  // Tanpa filter: halaman pertama = 20 event terbaru database audit sampai event teratas jawaban (event yang tersimpan
  // sesudah jawaban tidak ikut dibandingkan), urutan sama persis.
  const terbaru = sqlAudit(
    `SELECT string_agg(event_id::text, ',' ORDER BY seq DESC) FROM (
       SELECT event_id, seq FROM audit.audit_event
        WHERE seq <= (SELECT seq FROM audit.audit_event WHERE event_id = :'atas') ORDER BY seq DESC LIMIT 20) t`,
    { atas: pertama[0]?.event_id ?? "" },
  );
  expect(pertama.map((e) => e.event_id)).toEqual(terbaru.split(","));
  await expect(barisTabel(pAuditor)).toHaveCount(20);
  await expect(pAuditor.getByText(/Event terakhir tersinkron:/)).toBeVisible();

  // Gabungan filter: aktor Super Admin, peran, jenis event, jenis dan ID objek, hasil, rentang waktu.
  const harapan = idEventObjek(calon.accountId, "e_11");
  expect(harapan.length).toBeGreaterThanOrEqual(2); // cabut Konten + beri Verifikator
  const hasil = await cari(pAuditor, {
    "Dari (WIB)": wib(-60),
    "Sampai (WIB)": wib(60),
    "ID akun aktor": superAdmin.accountId,
    "Peran aktor": "super_admin",
    "Jenis event": "e_11",
    "Jenis objek": "account",
    "ID objek": calon.accountId,
    Hasil: "success",
  });
  expect(hasil.map((e) => e.event_id)).toEqual(harapan);
  for (const e of hasil) {
    expect(e.actor_account_id).toBe(superAdmin.accountId);
    expect(e.actor_roles).toContain("super_admin");
    expect([e.event_code, e.object_type, e.object_id, e.outcome]).toEqual(["e_11", "account", calon.accountId, "success"]);
  }
  await expect(barisTabel(pAuditor)).toHaveCount(harapan.length);
  await cuplik(pAuditor, "audit-log-filter");

  // Filter alamat IP: alamat sumber event yang sama mempertahankan hasil; alamat lain mengosongkan hasil.
  const ip = sqlAudit("SELECT host(source_ip) FROM audit.audit_event WHERE event_id = :'id'", { id: harapan[0] ?? "" });
  expect(ip).not.toBe("");
  const denganIp = await cari(pAuditor, { "ID objek": calon.accountId, "Jenis event": "e_11", "Alamat IP": ip });
  expect(denganIp.map((e) => e.event_id)).toEqual(harapan);
  const ipLain = await cari(pAuditor, { "ID objek": calon.accountId, "Alamat IP": "198.51.100.77" });
  expect(ipLain).toEqual([]);
  await expect(pAuditor.getByText("Tidak ada event yang cocok dengan filter ini.")).toBeVisible();

  // Rentang waktu di masa lalu mengosongkan hasil.
  expect(await cari(pAuditor, { "ID objek": calon.accountId, "Dari (WIB)": wib(-240), "Sampai (WIB)": wib(-180) })).toEqual([]);

  // NEGATIF: isian salah ditolak di layar tanpa permintaan ke API (server juga memvalidasi ulang, test Rust).
  await pAuditor.getByRole("button", { name: "Atur ulang" }).click();
  await isian(pAuditor, "ID akun aktor").fill("bukan-uuid");
  await isian(pAuditor, "Alamat IP").fill("1.2.3.4; DROP");
  let terkirim = false;
  const pantau = (r: Response): void => {
    if (new URL(r.url()).pathname === "/bff/backoffice/v1/audit-events") terkirim = true;
  };
  pAuditor.on("response", pantau);
  await pAuditor.getByRole("button", { name: "Cari", exact: true }).click();
  await expect(pAuditor.getByText("ID akun harus berupa UUID.")).toBeVisible();
  await expect(pAuditor.getByText("Alamat IP tidak valid.")).toBeVisible();
  await expect(isian(pAuditor, "ID akun aktor")).toHaveAttribute("aria-invalid", "true");
  pAuditor.off("response", pantau);
  expect(terkirim).toBe(false);
  // API menolak filter salah yang dikirim langsung (422), bukan mencari.
  expect((await bff(pAuditor, "GET", "/backoffice/v1/audit-events?source_ip=1.2.3.4%3B%20DROP")).status).toBe(422);
});

test("AL-3: hasil berhalaman 20 per halaman; Muat lebih banyak tanpa duplikat (US-1502 AC1)", async () => {
  const harapan = idEventObjek(sasaran.accountId);
  expect(harapan.length).toBeGreaterThan(20);
  const satu = await cari(pAuditor, { "ID objek": sasaran.accountId, "Jenis objek": "account" });
  expect(satu.map((e) => e.event_id)).toEqual(harapan.slice(0, 20));
  await expect(barisTabel(pAuditor)).toHaveCount(20);
  const lanjut = tungguDaftar(pAuditor, true);
  await pAuditor.getByRole("button", { name: "Muat lebih banyak" }).click();
  const dua = await itemDari(await lanjut);
  const semua = [...satu, ...dua].map((e) => e.event_id);
  expect(semua).toEqual(harapan.slice(0, semua.length));
  expect(new Set(semua).size).toBe(semua.length);
  if (semua.length === harapan.length) {
    await expect(pAuditor.getByRole("button", { name: "Muat lebih banyak" })).toHaveCount(0);
  }
  await expect(barisTabel(pAuditor)).toHaveCount(semua.length);
});

test("AL-4: detail event memuat field PRD §7.2 dan tidak pernah menampilkan NIK staf (US-1502 AC2)", async () => {
  const idGrant = sqlAudit(
    `SELECT event_id::text FROM audit.audit_event
      WHERE object_id = :'objek' AND event_code = 'e_11' AND action_name = 'sub_role_granted' AND 'staff_nik' = ANY(changed_fields)`,
    { objek: calon.accountId },
  );
  expect(idGrant).toMatch(/^[0-9a-f-]{36}$/);
  await cari(pAuditor, { "ID objek": calon.accountId, "Jenis event": "e_11" });
  const baris = barisTabel(pAuditor);
  const urutan = idEventObjek(calon.accountId, "e_11").indexOf(idGrant);
  expect(urutan).toBeGreaterThanOrEqual(0);
  await baris.nth(urutan).getByRole("button", { name: /^Lihat detail event E-11/ }).click();

  const detail = pAuditor.getByRole("region", { name: "Detail event" });
  await expect(detail.getByTestId("detail-event-id")).toHaveText(idGrant);
  for (const label of [
    "ID event",
    "Nomor urut",
    "Waktu aksi",
    "Waktu tersimpan",
    "Aktor",
    "Peran aktor",
    "Rekanan aktor",
    "Aksi",
    "Objek",
    "Subjek data",
    "Perusahaan atau fasyankes",
    "Komponen",
    "Alamat IP",
    "Perangkat atau user agent",
    "Versi aplikasi",
    "Hasil",
    "ID korelasi",
    "Field berubah",
  ]) {
    await expect(detail.locator("dt", { hasText: new RegExp(`^${label}$`) })).toHaveCount(1);
  }
  const seq = sqlAudit("SELECT seq FROM audit.audit_event WHERE event_id = :'id'", { id: idGrant });
  const korelasi = sqlAudit("SELECT correlation_id::text FROM audit.audit_event WHERE event_id = :'id'", { id: idGrant });
  await expect(detail).toContainText(seq);
  await expect(detail).toContainText(korelasi);
  await expect(detail).toContainText(superAdmin.accountId);
  await expect(detail).toContainText("super_admin");
  await expect(detail).toContainText("sub_role_granted");
  await expect(detail).toContainText(`account · ${calon.accountId}`);
  await expect(detail).toContainText("staff_nik");
  // `staff_nik` hanya nama field (FieldRule::name_only): ada di "Field berubah", tidak ada di nilai sesudah.
  await expect(detail.locator("pre").last()).toContainText('"sub_role": "verifier"');
  await expect(detail.locator("pre").last()).not.toContainText("staff_nik");

  // PRD §7.3: NIK tidak pernah lengkap; untuk NIK staf bahkan 4 digit terakhir tidak dicatat (hanya nama field).
  const teks = (await pAuditor.locator("body").innerText()).replace(/\s/g, "");
  expect(teks.includes(NIK_STAF), "NIK staf tampil di halaman").toBe(false);
  expect(teks.includes(NIK_STAF.slice(-8)), "potongan NIK staf tampil di halaman").toBe(false);
  // Isi event di database audit juga tanpa NIK staf (ADR-005).
  const isiEvent = sqlAudit("SELECT row_to_json(e)::text FROM audit.audit_event e WHERE event_id = :'id'", { id: idGrant });
  expect(isiEvent.includes(NIK_STAF)).toBe(false);
  await cuplik(pAuditor, "audit-log-detail");

  await detail.getByRole("button", { name: "Tutup" }).click();
  await expect(pAuditor.getByRole("region", { name: "Detail event" })).toHaveCount(0);
});

test("AL-5: Super Admin membuka Audit log tanpa tombol ekspor; API ekspor menolak tanpa E-12 (US-1502 AC1, US-1503 AC2)", async () => {
  const awal = tungguDaftar(pSuper);
  // TD-650: jawaban pemeriksaan hak ekspor layar sendiri ditunggu dulu, agar "tombol tidak ada" tidak lulus hanya
  // karena pemeriksaan belum selesai.
  const hakLayar = pSuper.waitForResponse(
    (r) => r.request().method() === "GET" && new URL(r.url()).pathname === "/bff/backoffice/v1/audit-export/access",
  );
  await pSuper.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await pSuper.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: "Audit log" }).click();
  expect((await itemDari(await awal)).length).toBe(20);
  expect((await hakLayar).status(), "pemeriksaan hak ekspor layar").toBe(403);
  await expect(barisTabel(pSuper)).toHaveCount(20);
  await expect(pSuper.getByRole("button", { name: "Cari", exact: true })).toBeVisible();
  // Tombol ekspor tidak pernah muncul setelah pemeriksaan hak ekspor selesai; 403 sub-peran tidak memunculkan
  // pesan "Hak ekspor belum dapat diperiksa" (pesan itu hanya untuk 429/503/CSRF).
  const hak = await bff(pSuper, "GET", "/backoffice/v1/audit-export/access");
  expect(hak.status).toBe(403);
  await expect(pSuper.getByRole("button", { name: "Ekspor CSV" })).toHaveCount(0);
  await expect(pSuper.getByText(/Ekspor CSV memuat hasil filter/)).toHaveCount(0);
  await expect(pSuper.getByText("Hak ekspor belum dapat diperiksa")).toHaveCount(0);
  // TD-651: tanpa detail terbuka, tabel selebar area konten (bukan ±60%).
  const lebarTabel = await pSuper.getByRole("region", { name: "Hasil audit log" }).evaluate((e) => e.getBoundingClientRect().width);
  const lebarWadah = await pSuper.getByRole("region", { name: "Hasil audit log" }).evaluate((e) => e.parentElement?.getBoundingClientRect().width ?? 0);
  expect(lebarTabel / lebarWadah, "lebar tabel terhadap wadah").toBeGreaterThan(0.98);
  await cuplik(pSuper, "audit-log-super-admin");

  expect((await bff(pSuper, "GET", `/backoffice/v1/audit-export?object_id=${sasaran.accountId}`)).status).toBe(403);
  await tungguRelayAudit();
  expect(sqlAudit("SELECT count(*) FROM audit.audit_event WHERE event_code = 'e_12' AND actor_account_id = :'akun'", { akun: superAdmin.accountId })).toBe("0");
});

/** Mengurai CSV RFC 4180 sederhana (sel berkutip, kutip digandakan, CRLF); sama dengan pengurai test Rust. */
function uraiCsv(teks: string): string[][] {
  const baris: string[][] = [];
  let sel = "";
  let row: string[] = [];
  let kutip = false;
  for (let i = 0; i < teks.length; i++) {
    const c = teks.charAt(i);
    if (kutip) {
      if (c === '"' && teks.charAt(i + 1) === '"') {
        sel += '"';
        i++;
      } else if (c === '"') kutip = false;
      else sel += c;
    } else if (c === '"') kutip = true;
    else if (c === ",") {
      row.push(sel);
      sel = "";
    } else if (c === "\n") {
      row.push(sel);
      baris.push(row);
      row = [];
      sel = "";
    } else if (c !== "\r") sel += c;
  }
  expect(kutip || sel !== "" || row.length > 0, "CSV terpotong").toBe(false);
  return baris;
}

test("AL-6: Auditor mengekspor hasil filter sebagai CSV termasking; E-12 tercatat (US-1503 AC1)", async () => {
  test.setTimeout(180_000);
  // AL-2 sampai AL-4 memakai sebagian besar batas laju Audit log Auditor (60 permintaan per menit per akun,
  // KEPUTUSAN-556); tombol ekspor hanya tampil bila pemeriksaan hak ekspor menjawab 200, jadi tunggu jendela berganti.
  let hak = 0;
  for (let i = 0; i < 20 && hak !== 200; i++) {
    hak = (await bff(pAuditor, "GET", "/backoffice/v1/audit-export/access")).status;
    if (hak !== 200) await jeda(5_000);
  }
  expect(hak, "hak ekspor Auditor").toBe(200);
  await pAuditor.goto(`${E2E.backoffice()}/audit-log`);
  await expect(pAuditor.getByRole("button", { name: "Ekspor CSV" })).toBeVisible();
  await expect(pAuditor.getByText(/Setiap ekspor tercatat di audit log/)).toBeVisible();
  const harapan = idEventObjek(calon.accountId, "e_11");
  await cari(pAuditor, { "ID objek": calon.accountId, "Jenis event": "e_11", Hasil: "success" });
  await cuplik(pAuditor, "audit-log-ekspor");

  const unduhan = pAuditor.waitForEvent("download");
  await pAuditor.getByRole("button", { name: "Ekspor CSV" }).click();
  const d = await unduhan;
  expect(d.suggestedFilename()).toMatch(/^audit-log-\d{8}T\d{6}Z\.csv$/);
  const aliran = await d.createReadStream();
  const potongan: Buffer[] = [];
  for await (const p of aliran) potongan.push(p as Buffer);
  const csv = Buffer.concat(potongan).toString("utf8");
  await expect(pAuditor.getByText("Berkas CSV diunduh. Peristiwa ekspor sudah tercatat.")).toBeVisible();

  const [kepala, ...isi] = uraiCsv(csv);
  expect(kepala?.slice(0, 3)).toEqual(["event_id", "occurred_at", "event_code"]);
  const kol = (n: string): number => kepala?.indexOf(n) ?? -1;
  expect(isi.map((r) => r[kol("event_id")])).toEqual(harapan);
  for (const r of isi) {
    expect([r[kol("event_code")], r[kol("object_id")], r[kol("outcome")]]).toEqual(["e_11", calon.accountId, "success"]);
  }
  expect(csv.includes(NIK_STAF)).toBe(false);

  // E-12: siapa (Auditor), filter (jenis event, hasil; ID objek hanya nama field, TD-103), jumlah baris. Ditulis ke
  // outbox sebelum berkas dibentuk; di sini dibaca setelah direlay ke database audit.
  await tungguRelayAudit();
  const e12 = sqlAudit(
    `SELECT json_build_object('n', count(*), 'aksi', min(action_name), 'peran', min(array_to_string(actor_roles, ',')),
            'sesudah', min(after_values::text), 'berubah', min(array_to_string(changed_fields, ',')))::text
       FROM audit.audit_event WHERE event_code = 'e_12' AND actor_account_id = :'akun'`,
    { akun: auditor.accountId },
  );
  const ev = JSON.parse(e12) as { n: number; aksi: string; peran: string; sesudah: string; berubah: string };
  expect(ev.n).toBe(1);
  expect(ev.aksi).toBe("audit_log_exported");
  expect(ev.peran).toBe("auditor");
  const sesudah = JSON.parse(ev.sesudah) as Record<string, unknown>;
  expect(sesudah["event_code"]).toBe("e_11");
  expect(sesudah["outcome"]).toBe("success");
  expect(Number(sesudah["row_count"])).toBe(harapan.length);
  expect(ev.berubah.split(",")).toContain("object_id");
  expect(ev.sesudah.includes(calon.accountId)).toBe(false);
});

test("AL-7 (TD-2542): di ponsel 390 px isian filter terlipat di balik tombol Filter yang meringkas filter yang diterapkan; desktop selalu terbuka", async () => {
  test.setTimeout(120_000);
  const p = pAuditor;
  const tabel = p.getByRole("table", { name: "Audit log, terbaru lebih dulu" });
  const tombol = p.getByRole("button", { name: /^Filter/ });
  await p.setViewportSize({ width: 1440, height: 900 });
  const awal = tungguDaftar(p);
  await p.goto(`${E2E.backoffice()}/audit-log`);
  await itemDari(await awal);
  // Desktop tidak berubah: tanpa tombol Filter, kesepuluh isian langsung tampil.
  await expect(tombol).toBeHidden();
  await expect(isian(p, "Jenis event")).toBeVisible();

  await p.setViewportSize({ width: 390, height: 844 });
  await expect(tombol).toBeVisible();
  await expect(tombol).toHaveAttribute("aria-expanded", "false");
  await expect(tombol).toContainText("Semua event");
  await expect(isian(p, "Jenis event")).toBeHidden();
  expect(await p.evaluate(() => document.documentElement.scrollWidth), "halaman melebar di 390 px").toBeLessThanOrEqual(390);
  const kotakTombol = await tombol.boundingBox();
  expect(kotakTombol?.height ?? 0, "tombol Filter terlalu pendek untuk disentuh").toBeGreaterThanOrEqual(44);
  const atasTerlipat = (await tabel.boundingBox())?.y ?? 0;

  await tombol.click();
  await expect(tombol).toHaveAttribute("aria-expanded", "true");
  await expect(isian(p, "Jenis event")).toBeVisible();
  const atasTerbuka = (await tabel.boundingBox())?.y ?? 0;
  // Sepuluh isian yang dilipat menghemat ruang yang besar sebelum tabel.
  expect(atasTerbuka - atasTerlipat, "filter terlipat tidak menghemat ruang").toBeGreaterThan(400);
  await isian(p, "Jenis event").selectOption("e_11");
  await isian(p, "Hasil").selectOption("success");
  const jawaban = tungguDaftar(p);
  await p.getByRole("button", { name: "Cari", exact: true }).click();
  const hasil = await itemDari(await jawaban);
  expect(hasil.length).toBeGreaterThan(0);
  for (const e of hasil) expect([e.event_code, e.outcome]).toEqual(["e_11", "success"]);
  await tombol.click();
  await expect(isian(p, "Jenis event")).toBeHidden();
  await expect(tombol).toContainText("Event: E-11 Hak akses atau peran · Hasil: Sukses");
  await expect(barisTabel(p)).toHaveCount(hasil.length);
  await cuplik(p, "audit-log-filter-terlipat");

  // NEGATIF: isian salah diketik lalu dilipat; Cari membuka lagi panel filter dan pesan galat terlihat, tanpa permintaan.
  await p.setViewportSize({ width: 390, height: 844 });
  await tombol.click();
  await isian(p, "ID akun aktor").fill("bukan-uuid");
  await tombol.click();
  await expect(tombol).toHaveAttribute("aria-expanded", "false");
  let terkirim = false;
  const pantau = (r: Response): void => {
    if (new URL(r.url()).pathname === "/bff/backoffice/v1/audit-events") terkirim = true;
  };
  p.on("response", pantau);
  await p.getByRole("button", { name: "Cari", exact: true }).click();
  await expect(p.getByText("ID akun harus berupa UUID.")).toBeVisible();
  await expect(tombol).toHaveAttribute("aria-expanded", "true");
  p.off("response", pantau);
  expect(terkirim).toBe(false);
  await p.setViewportSize({ width: 1440, height: 900 });
});

test("AL-8 (TD-2621, TD-2620): ringkasan waktu berformat Indonesia; detail event di 390 px digulir ke layar dan judulnya difokus", async () => {
  test.setTimeout(120_000);
  const p = pAuditor;
  const tombol = p.getByRole("button", { name: /^Filter/ });
  await p.setViewportSize({ width: 390, height: 844 });
  const awal = tungguDaftar(p);
  await p.goto(`${E2E.backoffice()}/audit-log`);
  await itemDari(await awal);
  await tombol.click();
  const dari = wib(-24 * 60);
  await isian(p, "Dari (WIB)").fill(dari);
  await isian(p, "Jenis event").selectOption("e_11");
  const jawaban = tungguDaftar(p);
  await p.getByRole("button", { name: "Cari", exact: true }).click();
  const hasil = await itemDari(await jawaban);
  expect(hasil.length).toBeGreaterThan(0);
  await tombol.click();
  // TD-2621: "Dari: 1 Mar 2027, 08.00 WIB", bukan "Dari: 2027-03-01 08:00".
  await expect(tombol).toContainText(/Dari: \d{1,2} \S{3} \d{4}, \d{2}\.\d{2} WIB · Event: E-11/);
  await expect(tombol).not.toContainText(dari.slice(0, 10));
  const dirCuplikan = process.env["E2E_CUPLIKAN"] ?? "";
  if (dirCuplikan !== "") await p.screenshot({ path: `${dirCuplikan}/audit-log-ringkasan-waktu-ponsel.png` });

  // TD-2620: tombol Lihat baris terakhir yang terlihat; panel detail ada di bawah seluruh tabel.
  const lihat = barisTabel(p).last().getByRole("button", { name: /^Lihat detail event E-11/ });
  await lihat.scrollIntoViewIfNeeded();
  await lihat.click();
  const detail = p.getByRole("region", { name: "Detail event" });
  await expect(detail.getByTestId("detail-event-id")).toBeVisible();
  const judul = detail.getByRole("heading", { level: 2 });
  await expect(judul).toBeFocused();
  await expect(judul).toBeInViewport();
  // Gulir halus selesai: awal panel berada di atas layar (scroll-margin-top), bukan sekadar terlihat sebagian di bawah.
  await expect.poll(async () => (await detail.boundingBox())?.y ?? 999, { timeout: 5_000 }).toBeLessThan(60);
  expect(await p.evaluate(() => document.documentElement.scrollWidth), "halaman melebar di 390 px").toBeLessThanOrEqual(390);
  // Cuplikan layar apa adanya (tanpa gulir ke atas, bukan halaman penuh): yang dilihat staf sesudah menekan Lihat.
  if (dirCuplikan !== "") await p.screenshot({ path: `${dirCuplikan}/audit-log-detail-sesudah-lihat-ponsel.png` });
  await detail.getByRole("button", { name: "Tutup" }).click();

  // NEGATIF: desktop, panel di samping tabel: tanpa pindah fokus (tetap di tombol Lihat) dan tanpa gulir halaman.
  await p.setViewportSize({ width: 1440, height: 900 });
  await p.evaluate(() => { window.scrollTo(0, 0); });
  const lihatDesktop = barisTabel(p).first().getByRole("button", { name: /^Lihat detail event E-11/ });
  await lihatDesktop.click();
  await expect(p.getByRole("region", { name: "Detail event" }).getByTestId("detail-event-id")).toBeVisible();
  await expect(lihatDesktop).toBeFocused();
  expect(await p.evaluate(() => window.scrollY)).toBe(0);
  await p.getByRole("region", { name: "Detail event" }).getByRole("button", { name: "Tutup" }).click();
});
