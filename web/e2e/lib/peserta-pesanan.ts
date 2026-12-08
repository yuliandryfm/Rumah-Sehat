// CR-051 P4: fixture peserta dan grup untuk wizard pesanan E2E. Data sintetis (nama "Peserta <grup> N", email
// `@example.com`, tanpa NIK) dibuat lewat SQL superuser database uji (pola KEPUTUSAN-970/974/976), milik perusahaan dengan
// NIB `nib` dan dibuat oleh HR `emailHr`. ID memakai `uuidv7()` bawaan PostgreSQL 18.

import { expect, type Page } from "@playwright/test";
import { sql } from "./fixture.ts";
import { E2E } from "./lingkungan.ts";

export interface GrupUji {
  readonly id: string;
  readonly nama: string;
  /** ID peserta anggota, urut pembuatan. */
  readonly peserta: readonly string[];
}

/** Grup baru `nama` berisi `jumlah` peserta baru perusahaan `nib`. */
export function buatGrupPeserta(nib: string, emailHr: string, nama: string, jumlah: number): GrupUji {
  const keluar = sql(
    E2E.dbSuperuser(),
    `WITH c AS (SELECT id FROM app.corporate_client WHERE nib = :'nib' AND deleted_at IS NULL),
          a AS (SELECT id FROM app.account WHERE email = :'email' AND status = 'active'),
          g AS (INSERT INTO app.corporate_participant_group (id, created_by, updated_by, corporate_client_id, name)
                SELECT uuidv7(), a.id, a.id, c.id, :'nama' FROM a, c RETURNING id, corporate_client_id, created_by),
          p AS (INSERT INTO app.corporate_participant (id, created_by, updated_by, corporate_client_id, full_name, email, birth_date)
                SELECT uuidv7(), g.created_by, g.created_by, g.corporate_client_id, 'Peserta ' || :'nama' || ' ' || n,
                       'e2e-' || md5(random()::text) || '@example.com', DATE '1990-01-01'
                  FROM g, generate_series(1, :'jumlah'::int) n RETURNING id, corporate_client_id, created_by),
          m AS (INSERT INTO app.corporate_participant_group_member
                  (id, created_by, updated_by, corporate_client_id, corporate_participant_group_id, corporate_participant_id)
                SELECT uuidv7(), p.created_by, p.created_by, p.corporate_client_id, g.id, p.id FROM g, p RETURNING corporate_participant_id)
     SELECT g.id::text FROM g UNION ALL SELECT corporate_participant_id::text FROM m`,
    { nib, email: emailHr, nama, jumlah: String(jumlah) },
  )
    .split("\n")
    .filter((s) => s !== "");
  const [id, ...peserta] = keluar;
  if (id === undefined || peserta.length !== jumlah) throw new Error("fixture grup peserta gagal dibuat");
  return { id, nama, peserta };
}

/** Peserta `idPeserta` (perusahaan yang sama) ditambahkan ke grup `idGrup`. */
export function tambahAnggota(idGrup: string, idPeserta: string): void {
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.corporate_participant_group_member
       (id, created_by, updated_by, corporate_client_id, corporate_participant_group_id, corporate_participant_id)
     SELECT uuidv7(), g.created_by, g.created_by, g.corporate_client_id, g.id, :'peserta'::uuid
       FROM app.corporate_participant_group g WHERE g.id = :'grup'::uuid`,
    { grup: idGrup, peserta: idPeserta },
  );
}

/** Langkah 3 wizard: pilih tepat grup `nama` (grup lain dilepas). */
export async function pilihGrup(p: Page, nama: readonly string[]): Promise<void> {
  const kotak = p.getByRole("group", { name: "Pilih peserta" }).getByRole("checkbox");
  for (const k of await kotak.all()) {
    const label = (await k.locator("xpath=..").innerText()).trim();
    const mau = nama.some((n) => label.startsWith(n));
    if ((await k.isChecked()) !== mau && (await k.isEnabled())) await k.setChecked(mau);
  }
  for (const n of nama) await expect(p.getByRole("checkbox", { name: new RegExp(`^${n}`) })).toBeChecked();
}

/** Angka "Peserta terpilih" di langkah 3 sesudah pratinjau dimuat. */
export function jumlahTerpilih(p: Page) {
  return p.locator(".kp-jumlah-terpilih__angka strong");
}
