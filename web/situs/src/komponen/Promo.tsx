import Link from "next/link";
import type { Konten } from "../konten/tipe.ts";
import { adaGambar, formatTanggal, GambarKonten, HeroHalaman, IsiKonten } from "./HalamanKonten.tsx";
import { Ikon, IkonLingkar } from "./Ikon.tsx";

/**
 * Tempat tayang promo kanal situs (CR-058, KEPUTUSAN-1702 opsi A): bagian Promo di Beranda, daftar `/promo`, dan
 * detail `/promo/{id}`. Isi seluruhnya dari CMS (konten `promo` yang sedang tayang di kanal situs); Markdown hanya
 * lewat renderer bersama `@rs/konten-aman` (`IsiKonten`), gambar hanya dari endpoint gambar publik (`adaGambar`).
 * Promo hanya informasi: tidak ada harga, potongan, atau voucher yang ditampilkan atau dihitung di sini (US-1802 AC3,
 * US-1101 AC4, PRD §2.2).
 */

/** Jumlah kartu promo di Beranda (keputusan pemilik CR-058: paling banyak tiga, terbaru dulu). */
export const BATAS_PROMO_BERANDA = 3;
/** Jumlah promo per halaman daftar (sama dengan daftar artikel). */
export const BATAS_PROMO_DAFTAR = 12;

/**
 * Catatan tetap di detail promo. Bersumber dari aturan produk, bukan teks pemasaran: promo hanya informasi dan tidak
 * mengubah harga di aplikasi (US-1802 AC3, US-1101 AC4).
 */
export const CATATAN_PROMO = "Promo ini berupa informasi. Harga layanan tetap mengikuti yang tampil di aplikasi Ruang Sehat saat pemesanan.";

/** Hanya konten berjenis promo yang dirender sebagai promo (pertahanan kedua di atas saringan backend). */
export function hanyaPromo(konten: readonly Konten[]): Konten[] {
  return konten.filter((k) => k.content_type === "promo");
}

/**
 * Chip dan tanggal tayang. Di detail (`label`) chip "Promo" tampil lebih dulu dan kategori menjadi chip bergaris; di
 * kartu (seksi dan halaman yang sudah berjudul Promo) hanya kategori CMS, sama seperti kartu artikel.
 */
function MetaPromo({ promo, label = false }: { promo: Konten; label?: boolean }) {
  const kategori = promo.category?.trim() ?? "";
  return (
    <p className="situs-artikel__meta">
      {label ? <span className="situs-chip">Promo</span> : null}
      {kategori === "" ? null : <span className={label ? "situs-chip situs-chip--garis" : "situs-chip"}>{kategori}</span>}
      <span className="situs-cap">{formatTanggal(promo.published_at) ?? "[Tanggal]"}</span>
    </p>
  );
}

/**
 * Kartu promo: gambar CMS (bila ada dan lolos aturan gambar) atau ikon label, kategori, tanggal tayang, judul. Seluruh
 * kartu dapat diklik lewat satu tautan di judul (pola kartu artikel).
 */
export function KartuPromo({ promo, tingkat }: { promo: Konten; tingkat: 2 | 3 }) {
  const Judul = tingkat === 2 ? "h2" : "h3";
  const gambar = adaGambar(promo) ? (promo.image ?? null) : null;
  return (
    <li className="situs-artikel situs-promo">
      {gambar === null ? (
        <span className="situs-promo__hias" aria-hidden="true">
          <IkonLingkar nama="promo" />
        </span>
      ) : (
        <span className="situs-artikel__foto situs-promo__foto">
          <img src={gambar.url} alt={gambar.alt_text} loading="lazy" decoding="async" />
        </span>
      )}
      <MetaPromo promo={promo} />
      <Judul className="situs-artikel__judul">
        <Link className="situs-tautan-kartu" href={`/promo/${promo.content_id}`} prefetch={false}>
          {promo.title}
        </Link>
      </Judul>
      <span className="situs-layanan__lanjut" aria-hidden="true">
        Lihat promo <Ikon nama="panah" />
      </span>
    </li>
  );
}

/** Bagian Promo di Beranda: tidak dirender sama sekali bila tidak ada promo yang sedang tayang. */
export function BagianPromoBeranda({ promo }: { promo: readonly Konten[] }) {
  const tampil = hanyaPromo(promo).slice(0, BATAS_PROMO_BERANDA);
  if (tampil.length === 0) return null;
  return (
    <section className="situs-sec situs-sec--putih" aria-labelledby="b-promo">
      <div className="situs-wadah situs-tumpuk situs-tumpuk--lebar">
        <div className="situs-kepala-baris">
          <div className="situs-kepala-sec">
            <p className="situs-eyebrow">Promo</p>
            <h2 id="b-promo">Promo yang sedang berlangsung</h2>
          </div>
          <Link className="situs-tautan-panah" href="/promo" prefetch={false}>
            Lihat semua promo <Ikon nama="panah" />
          </Link>
        </div>
        <ul className="situs-grid-promo situs-daftar">
          {tampil.map((p) => (
            <KartuPromo key={p.content_id} promo={p} tingkat={3} />
          ))}
        </ul>
      </div>
    </section>
  );
}

/** Halaman Promo: semua promo kanal situs yang sedang tayang, terbaru dulu, dengan halaman berikutnya lewat kursor. */
export function DaftarPromo({ promo, kursorBerikut }: { promo: readonly Konten[]; kursorBerikut: string | null }) {
  const tampil = hanyaPromo(promo);
  return (
    <section className="situs-halaman" aria-labelledby="p-judul">
      <div className="situs-halhero">
        <div className="situs-wadah situs-halhero__isi">
          <p className="situs-eyebrow">Informasi promo</p>
          <h1 id="p-judul">Promo</h1>
          <p className="situs-lead">Promo yang sedang berlangsung di Ruang Sehat. {CATATAN_PROMO}</p>
        </div>
      </div>
      <div className="situs-sec situs-sec--rapat">
        <div className="situs-wadah situs-tumpuk situs-tumpuk--lebar">
          {tampil.length === 0 ? (
            <div className="situs-promo-kosong">
              <IkonLingkar nama="promo" />
              <p className="situs-promo-kosong__judul">Belum ada promo yang sedang berlangsung.</p>
              <p>Sementara itu, lihat layanan yang tersedia di Ruang Sehat.</p>
              <p>
                <Link className="situs-tautan-panah" href="/layanan" prefetch={false}>
                  Lihat semua layanan <Ikon nama="panah" />
                </Link>
              </p>
            </div>
          ) : (
            <ul className="situs-grid-promo situs-daftar">
              {tampil.map((p) => (
                <KartuPromo key={p.content_id} promo={p} tingkat={2} />
              ))}
            </ul>
          )}
          {kursorBerikut === null ? null : (
            <p>
              <Link className="rs-btn rs-btn--secondary" href={`/promo?kursor=${encodeURIComponent(kursorBerikut)}`} prefetch={false}>
                Promo berikutnya
              </Link>
            </p>
          )}
        </div>
      </div>
    </section>
  );
}

/** Satu promo yang sedang tayang. */
export function DetailPromo({ promo }: { promo: Konten }) {
  return (
    <article className="situs-halaman">
      <HeroHalaman judul={promo.title}>
        <MetaPromo promo={promo} label />
      </HeroHalaman>
      <div className="situs-sec situs-sec--rapat">
        <div className="situs-baca situs-tumpuk">
          <p>
            <Link className="situs-tautan-panah situs-tautan-panah--balik" href="/promo" prefetch={false}>
              <Ikon nama="panah" /> Semua promo
            </Link>
          </p>
          {adaGambar(promo) ? (
            <div className="situs-bingkai">
              <GambarKonten konten={promo} />
            </div>
          ) : null}
          {/* Promo boleh tanpa isi (judul dan gambar saja): tanpa penanda isi kosong. */}
          {promo.body === null || promo.body === undefined || promo.body.trim() === "" ? null : <IsiKonten konten={promo} />}
          <p className="situs-promo-catatan" role="note">
            <Ikon nama="perisai" />
            <span>{CATATAN_PROMO}</span>
          </p>
        </div>
      </div>
    </article>
  );
}
