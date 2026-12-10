// US-1916 bagian K1 (TD-39; wireframe C13 bagian 3): Verifikator membuka menu Daftar perusahaan, menyaring status,
// mencari nama atau NIB, membuka anggota HR satu perusahaan (email tersamar, E-05 tercatat), dan perusahaan terhapus
// tidak tampil. Sub-peran lain (Keuangan) tidak melihat menu dan mendapat layar tanpa akses serta 403 dari API (AC3).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-perusahaan.spec.ts` (stack sekali pakai; KEPUTUSAN-816/
// 820), bukan oleh vitest atau scripts/verify.sh. Data sintetis dibuat langsung lewat superuser database uji (pendaftaran
// dan verifikasi perusahaan sudah diuji di korporat-cr021.spec.ts). Cuplikan desktop 1440 dan ponsel 390 hanya bila
// E2E_CUPLIKAN_US1916 diisi.

import { randomBytes } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { jeda, masuk } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, emailAcak, sql, uuidv7 } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";

test.describe.configure({ mode: "serial" });

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const konteks: BrowserContext[] = [];
let verifikator: Page;
let keuangan: Page;

/** Label unik run ini di semua nama perusahaan, supaya pencarian hanya mengenai data spec ini. */
const LABEL = randomBytes(3).toString("hex").toUpperCase();

interface Pt {
  readonly id: string;
  readonly nama: string;
  readonly nib: string;
}

const NAMA_HR = ["Sari Datauji", "Budi Datauji"] as const;
let aktif: Pt;
let menunggu: Pt;
let ditolak: Pt;
let nonaktif: Pt;
let terhapus: Pt;
const emailHr: string[] = [];

/** Perusahaan sintetis tercatat `menit` menit lalu, dengan `hr` akun HR (akun pertama Super Admin, kedua belum aktivasi). */
function perusahaan(akhiran: string, status: string, menit: number, hr = 0): Pt {
  const id = uuidv7();
  const nama = `PT Direktori ${LABEL} ${akhiran}`;
  const nib = String(9_200_000_000_000 + randomBytes(4).readUInt32BE(0));
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin, created_at, submitted_at)
       VALUES (:'id', :'nama', :'nib', :'npwp', 'Jl. Direktori Uji No. 9', '0215559876', :'status', 'self_registered',
               now() - make_interval(mins => ${String(menit)}), now() - make_interval(mins => ${String(menit)}));`,
    { id, nama, nib, npwp: `98${nib}`, status },
  );
  for (let i = 0; i < hr; i += 1) {
    const akun = uuidv7();
    const email = emailAcak(`hr-direktori-${String(i)}`);
    emailHr.push(email);
    sql(
      E2E.dbSuperuser(),
      `INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
         VALUES (:'akun', 'corporate_admin', 'korporat', :'subjek', :'email', :'status', now(), :'nama');
       INSERT INTO app.corporate_member (id, account_id, corporate_client_id, member_role) VALUES ('${uuidv7()}', :'akun', :'id', :'peran');`,
      {
        akun,
        subjek: `e2e-${uuidv7()}`,
        email,
        status: i === 0 ? "active" : "pending_activation",
        nama: NAMA_HR[i] ?? "HR Datauji",
        id,
        peran: i === 0 ? "super_admin" : "hr",
      },
    );
  }
  return { id, nama, nib };
}

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Cuplikan halaman penuh di dua lebar (pola korporat-data-legal.spec.ts). */
async function foto(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_US1916"];
  if (dir === undefined || dir === "") return;
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' }).catch(() => undefined);
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await p.evaluate(() => {
      window.scrollTo(0, 0);
    });
    await jeda(500);
    await p.screenshot({ path: `${dir}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  aktif = perusahaan("Aktif", "active", 10, 2);
  menunggu = perusahaan("Menunggu", "pending_verification", 20);
  ditolak = perusahaan("Ditolak", "rejected", 30);
  nonaktif = perusahaan("Nonaktif", "inactive", 40);
  terhapus = perusahaan("Terhapus", "active", 5);
  sql(E2E.dbSuperuser(), "UPDATE app.corporate_client SET deleted_at = now(), delete_reason = 'uji e2e' WHERE id = :'id'", { id: terhapus.id });
  const v = await buatAdmin("verifikator-direktori", ["verifier"]);
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
  const k = await buatAdmin("keuangan-direktori", ["finance"]);
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), k.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

const baris = (nama: string) => verifikator.getByRole("rowheader", { name: new RegExp(nama) });

test("DP-1: menu Daftar perusahaan; cari label run ini: empat perusahaan hidup terbaru dulu, yang terhapus tidak tampil", async () => {
  await verifikator.goto(E2E.backoffice());
  await verifikator.getByRole("navigation").getByRole("link", { name: "Daftar perusahaan" }).click();
  await expect(verifikator).toHaveURL(/\/perusahaan$/);
  await expect(verifikator.getByRole("heading", { level: 1, name: "Daftar perusahaan" })).toBeVisible();
  await verifikator.getByLabel("Nama badan usaha atau NIB").fill(LABEL);
  await verifikator.getByRole("button", { name: "Cari" }).click();
  await expect(baris(aktif.nama)).toBeVisible();
  const urutan = await verifikator.getByRole("table", { name: /Daftar perusahaan/ }).getByRole("rowheader").allTextContents();
  expect(urutan.map((t) => t.split("NIB")[0]?.trim())).toEqual([aktif.nama, menunggu.nama, ditolak.nama, nonaktif.nama]);
  await expect(verifikator.getByText(terhapus.nama)).toHaveCount(0);
  // NIB hanya tersamar; NPWP, alamat, dan telepon tidak tampil.
  const isi = await verifikator.content();
  for (const p of [aktif, menunggu, ditolak, nonaktif]) {
    expect(isi).not.toContain(p.nib);
    expect(isi).toContain(`************${p.nib.slice(-4)}`);
  }
  expect(isi).not.toContain("Jl. Direktori Uji No. 9");
  expect(isi).not.toContain("0215559876");
  await foto(verifikator, "10-daftar-perusahaan");
});

test("DP-2: saring status dan cari NIB persis", async () => {
  await verifikator.getByLabel("Status").selectOption("inactive");
  await expect(baris(nonaktif.nama)).toBeVisible();
  await expect(baris(aktif.nama)).toHaveCount(0);
  await verifikator.getByLabel("Status").selectOption("rejected");
  await expect(baris(ditolak.nama)).toBeVisible();
  await expect(baris(nonaktif.nama)).toHaveCount(0);
  await foto(verifikator, "11-saring-status");
  await verifikator.getByLabel("Status").selectOption("");
  await verifikator.getByLabel("Nama badan usaha atau NIB").fill(menunggu.nib);
  await verifikator.getByRole("button", { name: "Cari" }).click();
  await expect(baris(menunggu.nama)).toBeVisible();
  await expect(verifikator.getByRole("table", { name: /Daftar perusahaan/ }).getByRole("rowheader")).toHaveCount(1);
  await verifikator.getByLabel("Nama badan usaha atau NIB").fill(`${LABEL} Tidak Ada`);
  await verifikator.getByRole("button", { name: "Cari" }).click();
  await expect(verifikator.getByText("Tidak ada perusahaan yang cocok")).toBeVisible();
  await foto(verifikator, "12-hasil-kosong");
});

test("DP-3: panel anggota HR: peran, status akun, email tersamar; E-05 tercatat tanpa email", async () => {
  await verifikator.getByRole("button", { name: "Atur ulang" }).click();
  await verifikator.getByLabel("Nama badan usaha atau NIB").fill(LABEL);
  await verifikator.getByRole("button", { name: "Cari" }).click();
  await verifikator.getByRole("button", { name: `Buka ${aktif.nama}` }).click();
  const panel = verifikator.getByRole("region", { name: "Detail perusahaan" });
  const tabelHr = panel.getByRole("table", { name: /Anggota HR/ });
  await expect(tabelHr.getByRole("rowheader", { name: /Sari Datauji/ })).toBeVisible();
  await expect(tabelHr.getByText("Super Admin HR")).toBeVisible();
  await expect(tabelHr.getByText("Belum aktif atau nonaktif")).toBeVisible();
  await expect(panel.getByText("2 HR, 1 Super Admin HR aktif. Email tampil tersamar.")).toBeVisible();
  const isi = await verifikator.content();
  for (const e of emailHr) expect(isi).not.toContain(e);
  await foto(verifikator, "13-panel-anggota-hr");

  // Panel perusahaan Menunggu verifikasi menaut ke antrean verifikasi.
  await verifikator.getByRole("button", { name: `Buka ${menunggu.nama}` }).click();
  await expect(panel.getByRole("link", { name: "Verifikasi perusahaan" })).toBeVisible();
  await expect(panel.getByText("Belum ada anggota HR.")).toBeVisible();

  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await new Promise((r) => setTimeout(r, 1_000));
  }
  expect(sisa).toBe("0");
  expect(
    sql(
      E2E.dbAudit(),
      "SELECT count(*) FROM audit.audit_event WHERE event_code = 'e_05' AND action_name = 'corporate_hr_members_opened' AND tenant_id = :'t' AND object_type = 'corporate_client_detail'",
      { t: aktif.id },
    ),
  ).toBe("1");
  const isiAudit = sql(E2E.dbAudit(), "SELECT coalesce(string_agg((to_jsonb(e) - 'prev_hash' - 'event_hash')::text, E'\\n'), '') FROM audit.audit_event e WHERE tenant_id = :'t'", {
    t: aktif.id,
  });
  for (const s of [...emailHr, aktif.nib, NAMA_HR[0]]) expect(isiAudit.includes(s)).toBe(false);
});

test("DP-4: Keuangan tidak melihat menu, layar /perusahaan tanpa akses, API 403; HR perusahaan terhapus 404 bagi Verifikator", async () => {
  await keuangan.goto(E2E.backoffice());
  await expect(keuangan.getByRole("navigation").getByRole("link", { name: "Invoice korporat" })).toBeVisible();
  await expect(keuangan.getByRole("navigation").getByRole("link", { name: "Daftar perusahaan" })).toHaveCount(0);
  await keuangan.goto(`${E2E.backoffice()}/perusahaan`);
  await expect(keuangan.getByText("Tidak ada akses")).toBeVisible();
  await expect(keuangan.getByText(aktif.nama)).toHaveCount(0);
  await foto(keuangan, "14-tanpa-akses-keuangan");
  for (const jalur of [`/backoffice/v1/corporate-client-summaries?q=${LABEL}`, `/backoffice/v1/corporate-clients/${aktif.id}/hr-members`]) {
    const r = await bff(keuangan, "GET", jalur);
    expect(r.status).toBe(403);
    expect(rc(r.teks)).toBe(RC.tidakDiizinkan);
    expect(r.teks).not.toContain(aktif.nama);
  }
  const r = await bff(verifikator, "GET", `/backoffice/v1/corporate-clients/${terhapus.id}/hr-members`);
  expect(r.status).toBe(404);
  expect(r.teks).not.toContain(terhapus.nama);
});
