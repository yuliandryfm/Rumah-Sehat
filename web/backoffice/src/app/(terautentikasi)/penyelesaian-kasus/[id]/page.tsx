import { DetailCatatanPenyelesaian } from "../../../../komponen/penyelesaian/DetailCatatanPenyelesaian.tsx";
import { idAman } from "../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Detail catatan penyelesaian (US-1925 AC2–AC4). Otorisasi di API Rust. */
export default async function HalamanDetailPenyelesaian({
  params,
  searchParams,
}: {
  params: Promise<{ id: string }>;
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  const q = await searchParams;
  return <DetailCatatanPenyelesaian csrfToken={csrfToken} noteId={idAman(id)} baru={q["baru"] === "1"} />;
}
