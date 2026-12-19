import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { Beranda } from "../../../../komponen/beranda/Beranda.tsx";
import { APLIKASI } from "../../../../lib/navigasi.ts";

interface Props {
  readonly params: Promise<{ readonly slug: string }>;
}

function aplikasiDariSlug(slug: string) {
  return APLIKASI.find((a) => a.slug === slug);
}

export async function generateMetadata({ params }: Props): Promise<Metadata> {
  const a = aplikasiDariSlug((await params).slug);
  return { title: a === undefined ? "Halaman tidak ditemukan" : a.nama };
}

/**
 * Beranda satu aplikasi Back Office (CR-063): kartu antrean dan ringkasan milik aplikasi itu. Slug tidak dikenal = 404.
 * Aplikasi yang tidak dipegang ditangani kerangka (GerbangAplikasi); data tetap dibatasi API Rust (ADR-012).
 */
export default async function HalamanBerandaAplikasi({ params }: Props) {
  const a = aplikasiDariSlug((await params).slug);
  if (a === undefined) notFound();
  return <Beranda aplikasi={a.kode} />;
}
