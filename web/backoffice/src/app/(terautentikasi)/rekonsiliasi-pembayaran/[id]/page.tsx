import { DetailRekonsiliasi } from "../../../../komponen/rekonsiliasi/DetailRekonsiliasi.tsx";
import { idAman } from "../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Hasil satu putaran rekonsiliasi pembayaran korporat (US-1924). Otorisasi di API Rust. */
export default async function HalamanDetailRekonsiliasi({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <DetailRekonsiliasi csrfToken={csrfToken} putaranId={idAman(id)} />;
}
