import { FormCatatPenyelesaian } from "../../../../komponen/penyelesaian/FormCatatPenyelesaian.tsx";
import { awalCatatan } from "../../../../lib/penyelesaian/model.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Catat penyelesaian kasus khusus (US-1925 AC1); isian awal dari antrean kasus. Otorisasi di API Rust. */
export default async function HalamanCatatPenyelesaian({ searchParams }: { searchParams: Promise<Record<string, string | string[] | undefined>> }) {
  const { csrfToken } = await wajibSesi();
  return <FormCatatPenyelesaian csrfToken={csrfToken} awal={awalCatatan(await searchParams)} />;
}
