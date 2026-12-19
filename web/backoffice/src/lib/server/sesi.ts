import { cookieNames, type Session } from "@rs/bff-auth";
import { cookies } from "next/headers";
import { redirect } from "next/navigation";
import { cache } from "react";
import { BFF_APP, getCore } from "./bff.ts";

/**
 * Penjaga halaman terautentikasi (server component). Tanpa cookie sesi: langsung ke login tanpa menyentuh
 * Valkey. Dengan cookie: sesi dimuat dan batas tidak aktif/mutlak ditegakkan oleh `SessionManager`.
 * Kegagalan Valkey/OpenBao dilempar (jatuh ke `error.tsx` dengan kode referensi), bukan dianggap "belum masuk".
 * Mengembalikan token CSRF sesi untuk formulir keluar dan sesi itu sendiri (untuk profil menu, TD-89(a)).
 * Bukan otorisasi data: itu tetap di API Rust (ADR-012).
 */
export async function wajibSesi(): Promise<{ readonly csrfToken: string; readonly sesi: Session }> {
  const nilai = (await cookies()).get(cookieNames(BFF_APP).session)?.value;
  if (nilai === undefined) {
    redirect("/auth/login");
  }
  const core = await getCore();
  const hasil = await core.sessions.load(nilai);
  if (hasil.status !== "active") {
    redirect("/auth/login");
  }
  return { csrfToken: hasil.session.csrfToken, sesi: hasil.session };
}

/** {@link wajibSesi} sekali per permintaan halaman (React `cache`): tata letak dan halaman berbagi sesi yang sama. */
export const sesiPermintaan = cache(wajibSesi);
