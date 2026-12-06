import { cookieNames, type BffCore, type Session } from "@rs/bff-auth";
import { cookies } from "next/headers";
import { redirect } from "next/navigation";
import { BFF_APP, getCore } from "./bff.ts";
import { hashSubjek } from "./subjek.ts";

/**
 * Penjaga halaman terautentikasi (server component). Tanpa cookie sesi: langsung ke login tanpa menyentuh
 * Valkey. Dengan cookie: sesi dimuat dan batas tidak aktif/mutlak ditegakkan oleh `SessionManager`.
 * Kegagalan Valkey/OpenBao dilempar (jatuh ke `error.tsx` dengan kode referensi), bukan dianggap "belum masuk".
 * Mengembalikan token CSRF sesi untuk formulir keluar. Bukan otorisasi data: itu tetap di API Rust (ADR-012).
 */
export async function wajibSesi(): Promise<{ readonly csrfToken: string }> {
  const { session } = await sesiAktif();
  return { csrfToken: session.csrfToken };
}

/**
 * `wajibSesi` ditambah hash subjek sesi (halaman pemulihan rekan: pengikat niat jawaban rekan, review keamanan C-3,
 * KEPUTUSAN-1083). Token sesi dibuka di server; kegagalan membuka token dilempar (jatuh ke `error.tsx`), tidak
 * pernah dianggap subjek kosong.
 */
export async function wajibSesiDenganSubjek(): Promise<{ readonly csrfToken: string; readonly subjek: string }> {
  const { core, session } = await sesiAktif();
  const tokens = await core.sessions.tokens(session);
  return { csrfToken: session.csrfToken, subjek: hashSubjek(tokens.sub) };
}

async function sesiAktif(): Promise<{ readonly core: BffCore; readonly session: Session }> {
  const nilai = (await cookies()).get(cookieNames(BFF_APP).session)?.value;
  if (nilai === undefined) {
    redirect("/auth/login");
  }
  const core = await getCore();
  const hasil = await core.sessions.load(nilai);
  if (hasil.status !== "active") {
    redirect("/auth/login");
  }
  return { core, session: hasil.session };
}
