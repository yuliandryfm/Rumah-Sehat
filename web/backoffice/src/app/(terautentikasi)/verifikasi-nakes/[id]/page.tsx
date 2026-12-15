import { DetailVerifikasiNakes } from "../../../../komponen/verifikasi-nakes/DetailVerifikasiNakes.tsx";
import { idAman } from "../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Detail pengajuan satu tenaga kesehatan (US-203 AC1-AC3). Otorisasi di API Rust. */
export default async function HalamanDetailVerifikasiNakes({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <DetailVerifikasiNakes csrfToken={csrfToken} healthWorkerId={idAman(id)} />;
}
