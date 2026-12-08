import { DetailMutasi } from "../../../../komponen/mutasi/DetailMutasi.tsx";
import { idAman } from "../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Detail mutasi bank (US-1910 AC1a, AC5, AC8). Otorisasi di API Rust. */
export default async function HalamanDetailMutasi({
  params,
  searchParams,
}: {
  params: Promise<{ id: string }>;
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  const q = await searchParams;
  return <DetailMutasi csrfToken={csrfToken} entryId={idAman(id)} baru={q["baru"] === "1"} />;
}
