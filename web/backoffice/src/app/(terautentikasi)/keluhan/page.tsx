import { AntreanKeluhan } from "../../../komponen/keluhan/AntreanKeluhan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export default async function HalamanKeluhan() {
  const { csrfToken } = await wajibSesi();
  return <AntreanKeluhan csrfToken={csrfToken} />;
}
