// Fixture E2E (KHUSUS E2E): akun admin Ruang Sehat (Verifikator, Konten) dan pembacaan database. Kelola admin
// (US-208) bukan cakupan F1-T110, jadi akun admin dibuat langsung: pengguna realm `admin` lewat Admin REST Keycloak
// (kredensial admin master sekali pakai) dan baris `app.account` + `app.rs_admin_role` lewat superuser database uji,
// pola sama dengan `identity_support::new_admin` di test integrasi Rust. Faktor kedua didaftarkan saat masuk pertama
// di peramban (Configure OTP wajib di realm `admin`).

import { randomBytes } from "node:crypto";
import { execFileSync } from "node:child_process";
import { E2E } from "./lingkungan.ts";
import { akunBaru, type Akun } from "./mfa.ts";

export type SubPeranAdmin = "verifier" | "content" | "customer_service";

/** Password sintetis acak yang memenuhi kebijakan password realm (panjang, campuran kelas karakter). */
export function passwordAcak(): string {
  return `Uji-${randomBytes(12).toString("base64url")}-9a`;
}

/** UUIDv7 (RFC 9562): primary key memakai UUIDv7 (ADR-002). */
export function uuidv7(): string {
  const b = randomBytes(16);
  b.writeUIntBE(Date.now(), 0, 6);
  b[6] = ((b[6] ?? 0) & 0x0f) | 0x70;
  b[8] = ((b[8] ?? 0) & 0x3f) | 0x80;
  const h = b.toString("hex");
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}

export function emailAcak(awalan: string): string {
  return `${awalan}-${randomBytes(5).toString("hex")}@uji.invalid`;
}

function envPg(url: string): NodeJS.ProcessEnv {
  const u = new URL(url);
  return {
    ...process.env,
    PGHOST: u.hostname,
    PGPORT: u.port,
    PGUSER: decodeURIComponent(u.username),
    PGPASSWORD: decodeURIComponent(u.password),
    PGDATABASE: u.pathname.replace(/^\//, ""),
    PGSSLMODE: "disable",
  };
}

/** Menjalankan SQL lewat psql; URL koneksi lewat variabel lingkungan PG* (tidak tampil di argumen proses). */
export function sql(url: string, perintah: string, variabel: Record<string, string> = {}): string {
  const args = ["-X", "-q", "-At", "-v", "ON_ERROR_STOP=1"];
  for (const [k, v] of Object.entries(variabel)) args.push("-v", `${k}=${v}`);
  return execFileSync("psql", args, { input: perintah, env: envPg(url), encoding: "utf8" }).trim();
}

async function tokenAdminMaster(): Promise<string> {
  const { user, password } = E2E.kcAdmin();
  const r = await fetch(`${E2E.keycloak()}/realms/master/protocol/openid-connect/token`, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ grant_type: "password", client_id: "admin-cli", username: user, password }),
  });
  if (!r.ok) throw new Error(`token admin master Keycloak gagal (HTTP ${String(r.status)})`);
  const j = (await r.json()) as { access_token: string };
  return j.access_token;
}

/** ID eksekusi autentikator `providerId` di flow `alur` realm `realm` (pola `buka_kode_pemulihan` keycloak_check.py). */
export async function idEksekusi(realm: string, alur: string, providerId: string): Promise<string> {
  const token = await tokenAdminMaster();
  const r = await fetch(`${E2E.keycloak()}/admin/realms/${realm}/authentication/flows/${alur}/executions`, {
    headers: { Authorization: `Bearer ${token}` },
  });
  if (!r.ok) throw new Error(`eksekusi flow ${alur} tidak terbaca (HTTP ${String(r.status)})`);
  const daftar = (await r.json()) as { id: string; providerId?: string }[];
  const e = daftar.find((x) => x.providerId === providerId);
  if (e === undefined) throw new Error(`autentikator ${providerId} tidak ada di flow ${alur}`);
  return e.id;
}

/** Admin Ruang Sehat baru dengan sub-peran `peran`; mengembalikan akun (password, belum ada TOTP) dan ID akun. */
export async function buatAdmin(awalan: string, peran: readonly SubPeranAdmin[]): Promise<{ akun: Akun; accountId: string }> {
  const email = emailAcak(awalan);
  const password = passwordAcak();
  const token = await tokenAdminMaster();
  const r = await fetch(`${E2E.keycloak()}/admin/realms/admin/users`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify({
      username: email,
      email,
      firstName: "Admin",
      lastName: "Sintetis",
      enabled: true,
      emailVerified: true,
      credentials: [{ type: "password", value: password, temporary: false }],
    }),
  });
  const lokasi = r.headers.get("location") ?? "";
  if (r.status !== 201 || !lokasi.includes("/users/")) {
    throw new Error(`pembuatan pengguna realm admin gagal (HTTP ${String(r.status)})`);
  }
  const subjek = lokasi.slice(lokasi.lastIndexOf("/") + 1);
  const accountId = uuidv7();
  const peranSql = peran
    .map((p) => `INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ('${uuidv7()}', :'akun', '${p}');`)
    .join("\n");
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
       VALUES (:'akun', 'rs_admin', 'admin', :'subjek', :'email', 'active', now(), 'Admin Sintetis E2E');
     ${peranSql}`,
    { akun: accountId, subjek, email },
  );
  return { akun: akunBaru(email, password), accountId };
}
