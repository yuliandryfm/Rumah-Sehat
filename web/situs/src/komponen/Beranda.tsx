import Link from "next/link";
import { FOTO, FOTO_BERANDA_LAYANAN } from "../konten/foto.ts";
import { pisahPembuka, tanpaSisa, teksPolos, uraiLayanan } from "../konten/struktur.ts";
import { TEKS_BAWAAN, type TeksSitus } from "../konten/teks-situs.ts";
import type { Konten } from "../konten/tipe.ts";
import { KartuArtikel } from "./Artikel.tsx";
import { FotoStatis, fotoLayak } from "./FotoStatis.tsx";
import { adaGambar, GambarKonten } from "./HalamanKonten.tsx";
import { Ikon, IkonLingkar, type NamaIkon } from "./Ikon.tsx";
import { BlokMarkdown } from "@rs/konten-aman";
import { OrnamenGelap, OrnamenHero } from "./Ornamen.tsx";
import { BagianPromoBeranda } from "./Promo.tsx";
import { SliderLayanan } from "./SliderLayanan.tsx";
import { TidakDiketahui } from "./TidakDiketahui.tsx";

export interface DataBeranda {
  /** Halaman `home` yang sedang tayang; `null` bila belum ada (tampil penanda, bukan teks karangan). */
  beranda: Konten | null;
  layanan: Konten | null;
  untukPerusahaan: Konten | null;
  artikelTerbaru: Konten[];
  /** Promo kanal situs yang sedang tayang, terbaru dulu (CR-058); kosong atau tidak diisi = bagian Promo tidak tampil. */
  promoTerbaru?: Konten[];
  /** Teks pemasaran dari CMS (CR-043); tanpa nilai dipakai teks bawaan (`TEKS_BAWAAN`). */
  teks?: TeksSitus;
}

/**
 * Teks tetap di kode, faktual dan bersumber (CR-033 C-03; anti-halu: tanpa angka pengguna, rating, testimoni,
 * nama rekanan). Klaim publik tetap menunggu persetujuan teks final (brief situs §12 butir 4).
 */
const CHIP_NILAI: readonly { teks: string; sumber: string }[] = [
  { teks: "Tujuh layanan terpadu", sumber: "BRIEF" },
  { teks: "Panggilan video tidak direkam", sumber: "BRD BR-016" },
  { teks: "Android & iOS", sumber: "BRIEF" },
];
/**
 * Kartu mengambang hero: ikon dan penempatan tetap di kode, teks (label dan nilai) dari CMS (CR-043, slot
 * `hero_cards`; bawaan = teks mockup apa adanya atas keputusan user, `[USER]` 2026-11-28 "A", KEPUTUSAN-494).
 */
const GAYA_KARTU_MENGAMBANG: readonly { ikon: NamaIkon; kelas: string }[] = [
  { ikon: "video", kelas: "situs-mengambang--a" },
  { ikon: "struk", kelas: "situs-mengambang--b" },
];
const UBIN_PONSEL: readonly NamaIkon[] = ["konsultasi", "psikolog", "klinik", "lab", "home-visit", "belanja"];

/** Ilustrasi UI bergaya (bukan tangkapan layar, bukan data nyata): bingkai ponsel dengan bentuk abstrak. */
function MockupPonsel() {
  return (
    <div className="situs-ponsel" aria-hidden="true">
      <div className="situs-ponsel__layar">
        <span className="situs-ponsel__poni" />
        <span className="situs-ponsel__garis situs-ponsel__garis--judul" />
        <span className="situs-ponsel__garis situs-ponsel__garis--pendek" />
        <span className="situs-ponsel__cari" />
        <span className="situs-ponsel__ubin">
          {UBIN_PONSEL.map((n) => (
            <span key={n} className="situs-ponsel__satu">
              <IkonLingkar nama={n} kelas="situs-ikon-lingkar--kecil" />
              <span className="situs-ponsel__garis situs-ponsel__garis--label" />
            </span>
          ))}
        </span>
        <span className="situs-ponsel__kartu">
          <span className="situs-ponsel__avatar" />
          <span className="situs-ponsel__baris">
            <span className="situs-ponsel__garis situs-ponsel__garis--pendek" />
            <span className="situs-ponsel__garis situs-ponsel__garis--label" />
          </span>
        </span>
      </div>
    </div>
  );
}

/** Visual hero (C-03): gambar CMS dalam bingkai bila ada; selain itu mockup ponsel di atas blob daun. */
function VisualHero({ beranda, kartu }: { beranda: Konten | null; kartu: TeksSitus["kartuHero"] }) {
  return (
    <div className="situs-visual">
      <OrnamenHero />
      {beranda !== null && adaGambar(beranda) ? (
        <div className="situs-bingkai situs-bingkai--hero">
          <GambarKonten konten={beranda} />
        </div>
      ) : fotoLayak(FOTO.heroBeranda) ? (
        // Foto hero (desain Stitch): satu-satunya foto yang dimuat segera; tanpa foto layak, mockup ponsel.
        <div className="situs-bingkai situs-bingkai--hero">
          <FotoStatis foto={FOTO.heroBeranda} prioritas />
        </div>
      ) : (
        <MockupPonsel />
      )}
      {kartu.map((k, i) => (
        <p key={GAYA_KARTU_MENGAMBANG[i]?.kelas} className={`situs-mengambang ${GAYA_KARTU_MENGAMBANG[i]?.kelas ?? ""}`}>
          <IkonLingkar nama={GAYA_KARTU_MENGAMBANG[i]?.ikon ?? "struk"} kelas="situs-ikon-lingkar--kecil" />
          <span className="situs-mengambang__teks">
            <span className="situs-mengambang__label">{k.label}</span>
            <span className="situs-mengambang__isi">{k.isi}</span>
          </span>
        </p>
      ))}
    </div>
  );
}

/**
 * Isi Beranda (wireframe s01 bagian 1, konsep A brief §7): hero, Layanan, Promo (CR-058, hanya bila ada promo
 * tayang), Untuk Perusahaan, artikel terbaru.
 */
export function Beranda({ data }: { data: DataBeranda }) {
  const { beranda, layanan, untukPerusahaan, artikelTerbaru } = data;
  const teks = data.teks ?? TEKS_BAWAAN;
  const isiBeranda = beranda === null ? null : pisahPembuka(beranda.body);
  const pembukaBeranda = isiBeranda?.pembuka ?? null;
  const uraianLayanan = uraiLayanan(layanan?.body, FOTO_BERANDA_LAYANAN);
  const pembukaKorporat = (untukPerusahaan === null ? null : pisahPembuka(untukPerusahaan.body))?.pembuka ?? null;
  const sorotanKorporat = (uraiLayanan(untukPerusahaan?.body)?.kartu ?? []).slice(0, 4);
  return (
    <>
      <div className="situs-hero">
        <div className="situs-wadah situs-hero__grid">
          <div className="situs-hero__teks">
            <p className="situs-eyebrow">Aplikasi kesehatan Ruang Sehat</p>
            {beranda === null ? (
              <>
                <h1>
                  [Judul utama dari CMS] <TidakDiketahui />
                </h1>
                <p className="situs-lead">
                  [Kalimat pembuka tentang Ruang Sehat dari CMS.] <TidakDiketahui />
                </p>
              </>
            ) : (
              <>
                <h1>{beranda.title}</h1>
                {pembukaBeranda === null ? null : <BlokMarkdown nodes={[pembukaBeranda]} kelas="situs-md situs-lead" />}
              </>
            )}
            <div className="situs-cta">
              <Link className="situs-btn situs-btn--utama" href="/unduh" prefetch={false}>
                Unduh aplikasi
              </Link>
              <Link className="situs-btn situs-btn--sekunder" href="/untuk-perusahaan" prefetch={false}>
                Untuk Perusahaan
              </Link>
            </div>
            <ul className="situs-chip-nilai situs-daftar" aria-label="Sorotan Ruang Sehat">
              {CHIP_NILAI.map((c) => (
                <li key={c.teks}>
                  <Ikon nama="cek" />
                  {c.teks}
                </li>
              ))}
            </ul>
          </div>
          <VisualHero beranda={beranda} kartu={teks.kartuHero} />
        </div>
      </div>
      <section className="situs-sec" aria-labelledby="b-layanan">
        <div className="situs-wadah situs-tumpuk situs-tumpuk--lebar">
          {uraianLayanan === null ? (
            <div className="situs-kepala-sec">
              <p className="situs-eyebrow">Untuk pasien</p>
              {layanan === null ? (
                <>
                  <h2 id="b-layanan">Layanan</h2>
                  <p className="situs-lead">
                    [Ringkasan layanan dari CMS.] <TidakDiketahui />
                  </p>
                </>
              ) : (
                <h2 id="b-layanan">{layanan.title}</h2>
              )}
            </div>
          ) : (
            <SliderLayanan
              label={teks.tab}
              kartu={uraianLayanan.kartu.map(tanpaSisa)}
              kepala={
                <div className="situs-kepala-sec">
                  <p className="situs-eyebrow">Untuk pasien</p>
                  <h2 id="b-layanan">{layanan?.title}</h2>
                </div>
              }
            />
          )}
          <p>
            <Link className="situs-tautan-panah" href="/layanan" prefetch={false}>
              Lihat semua layanan <Ikon nama="panah" />
            </Link>
          </p>
        </div>
      </section>
      <BagianPromoBeranda promo={data.promoTerbaru ?? []} />
      <section className="situs-sec situs-sec--gelap" aria-labelledby="b-korporat">
        <div className="situs-wadah situs-korporat">
          <OrnamenGelap />
          <div className="situs-tumpuk">
            <p className="situs-eyebrow">Untuk HR dan perusahaan</p>
            <h2 id="b-korporat">Untuk Perusahaan</h2>
            <p className="situs-lead">
              {untukPerusahaan === null ? (
                <>
                  [Ringkasan layanan korporat dari CMS.] <TidakDiketahui />
                </>
              ) : (
                untukPerusahaan.title
              )}
            </p>
            {pembukaKorporat === null ? null : <p>{teksPolos(pembukaKorporat)}</p>}
            <p className="situs-cta">
              <Link className="situs-btn situs-btn--terang" href="/untuk-perusahaan" prefetch={false}>
                Pelajari layanan perusahaan
              </Link>
            </p>
          </div>
          <div className="situs-korporat__kolom">
            {fotoLayak(FOTO.korporatBeranda) ? (
              <figure className="situs-korporat__foto">
                <FotoStatis foto={FOTO.korporatBeranda} />
              </figure>
            ) : null}
            {sorotanKorporat.length === 0 ? (
              fotoLayak(FOTO.korporatBeranda) ? null : (
                <div className="situs-korporat__hias" aria-hidden="true">
                  <IkonLingkar nama="korporat" kelas="situs-ikon-lingkar--besar" />
                </div>
              )
            ) : (
              <div className="situs-kaca">
                <p className="situs-kaca__judul" id="b-korporat-sorotan">
                  Di halaman Untuk Perusahaan
                </p>
                <ul className="situs-daftar situs-sorotan" aria-labelledby="b-korporat-sorotan">
                  {sorotanKorporat.map((k) => (
                    <li key={k.id}>
                      <Ikon nama="cek" />
                      <span>{k.judul}</span>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </div>
        </div>
      </section>
      <section className="situs-sec" aria-labelledby="b-artikel">
        <div className="situs-wadah situs-tumpuk situs-tumpuk--lebar">
          <div className="situs-kepala-baris">
            <div className="situs-kepala-sec">
              <p className="situs-eyebrow">Edukasi kesehatan</p>
              <h2 id="b-artikel">Artikel terbaru</h2>
            </div>
            <Link className="situs-tautan-panah" href="/artikel" prefetch={false}>
              Lihat semua artikel <Ikon nama="panah" />
            </Link>
          </div>
          {artikelTerbaru.length === 0 ? (
            <p>
              Belum ada artikel. <TidakDiketahui />
            </p>
          ) : (
            <ul className="situs-grid-artikel situs-daftar">
              {artikelTerbaru.map((a) => (
                <KartuArtikel key={a.content_id} artikel={a} tingkat={3} />
              ))}
            </ul>
          )}
        </div>
      </section>
    </>
  );
}
