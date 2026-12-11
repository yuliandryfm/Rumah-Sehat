import { ParameterBisnis } from "../../../komponen/parameter-bisnis/ParameterBisnis.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/** Parameter bisnis PB-01-PB-10 dan PB-15-PB-20 (US-812). Hanya Super Admin; otorisasi di API Rust. */
export default async function HalamanParameterBisnis() {
  const { csrfToken } = await wajibSesi();
  return <ParameterBisnis csrfToken={csrfToken} />;
}
