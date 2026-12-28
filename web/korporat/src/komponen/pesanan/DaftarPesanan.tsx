"use client";

import { Alert, Button, ChevronCell, ChevronHeader, ClickableRow, DataTable, EmptyState, Icon, PageHeader, Skeleton, StatusBadge, TwoLineCell } from "@rs/ui";
import Link from "next/link";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { angka } from "../../lib/impor/model.ts";
import {
  buatKlienPesanan,
  type Gagal,
  type JumlahStatusPesanan,
  type KlienPesanan,
  type RingkasanPesanan,
  type StatusPesanan,
} from "../../lib/pesanan/klien.ts";
import {
  PANJANG_CARI_NOMOR_MAKS,
  RUTE_BUAT_PESANAN,
  cariNomorSah,
  labelLokasi,
  labelStatusPesanan,
  nomorPesanan,
  rutePesanan,
  tabStatusPesanan,
  teksJumlahPeserta,
} from "../../lib/pesanan/model.ts";
import { KepalaHero } from "../KepalaHero.tsx";
import { SelPelaksanaan } from "./SelPelaksanaan.tsx";

export interface DaftarPesananProps {
  readonly csrfToken: string;
  /** Jeda sebelum pencarian nomor dikirim saat mengetik (ms). Enter mengirim seketika. */
  readonly jedaCari?: number;
  /** Hanya untuk test. */
  readonly klien?: KlienPesanan;
  readonly arahkan?: (url: string) => void;
}

/** Jeda bawaan pencarian sambil mengetik (sama dengan daftar peserta). */
const JEDA_CARI_BAWAAN = 400;

/**
 * Daftar pesanan perusahaan (brief web korporat KR-25, CR-047 Paket 2): nomor pesanan `PK-YYMMDD-XXXXXX` (TD-573,
 * KEPUTUSAN-1883; tautan baris seperti mockup pesanan), paket, rekanan, pelaksanaan (jadwal berlaku di zona lokasi,
 * TD-351), lokasi, jumlah peserta, dan status pesanan (UP-80), terbaru dulu, dengan halaman berikutnya lewat "Muat lebih
 * banyak", serta pencarian nomor pesanan penuh atau sebagian (TD-910; dicari di server, hanya pesanan perusahaan
 * sendiri). Tab status dengan jumlah (TD-854, mockup pesanan `docs/design/korporat-2026-12/mockup-pesanan.html`, gaya
 * chip saringan arah B seperti TD-1360): jumlah dari server untuk seluruh pesanan perusahaan, saringan status dikirim ke
 * server dan dapat digabung dengan pencarian nomor. Kaki tabel "Menampilkan 1–n dari m pesanan" bila tidak mencari.
 * Status invoice, saringan lokasi, urutan, dan paginasi bernomor belum ada (TD-351, TD-501). Ponsel (<600 px, TD-853): kolom selain
 * layanan disembunyikan; nomor, pelaksanaan, status, peserta, dan lokasi tampil di bawah nama layanan tanpa gulir samping.
 * Perusahaan yang belum Aktif dijawab server 403 dan ditampilkan sebagai layar akses. Isolasi data perusahaan
 * ditegakkan API Rust (ADR-028), bukan layar ini.
 */
export function DaftarPesanan({ csrfToken, jedaCari = JEDA_CARI_BAWAAN, klien, arahkan }: DaftarPesananProps) {
  const api = useMemo(() => klien ?? buatKlienPesanan(csrfToken), [klien, csrfToken]);
  const idCari = useId();
  const idPetunjuk = useId();
  const [teks, setTeks] = useState("");
  const [cari, setCari] = useState("");
  // Tab status terpilih (TD-854); null = Semua.
  const [status, setStatus] = useState<StatusPesanan | null>(null);
  const [jumlah, setJumlah] = useState<JumlahStatusPesanan | null>(null);
  const [butir, setButir] = useState<readonly RingkasanPesanan[] | null>(null);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatLanjut, setGalatLanjut] = useState<Gagal | null>(null);
  const [memuat, setMemuat] = useState(false);
  // Perusahaan sudah punya pesanan (daftar tanpa pencarian pernah berisi): kotak cari tetap tampil saat hasil kosong.
  const [adaPesanan, setAdaPesanan] = useState(false);
  // Nomor permintaan terakhir: jawaban pencarian lama yang tiba belakangan tidak menimpa hasil terbaru.
  const urutan = useRef(0);
  const teksSah = cariNomorSah(teks);

  /** Satu halaman sesuai saringan saat ini; argumen yang tidak dipakai tidak dikirim. */
  const muat = (cursor?: string) =>
    status !== null
      ? api.daftar(cursor, cari === "" ? undefined : cari, status)
      : cari === ""
        ? cursor === undefined
          ? api.daftar()
          : api.daftar(cursor)
        : api.daftar(cursor, cari);

  useEffect(() => {
    const nomor = ++urutan.current;
    setGalatLanjut(null);
    // Kursor saringan lama tidak boleh dipakai untuk saringan baru: tombol halaman berikutnya hilang sampai jawaban tiba.
    setLanjut(null);
    void (async () => {
      const h = await muat();
      if (nomor !== urutan.current) return;
      if (h.ok) {
        setGalat(null);
        setButir(h.data.items);
        setLanjut(h.data.hasMore ? h.data.nextCursor : null);
        setJumlah(h.data.jumlah ?? null);
        if (cari !== "" || status !== null || h.data.items.length > 0 || (h.data.jumlah?.total ?? 0) > 0) setAdaPesanan(true);
      } else {
        setGalat(h);
        setButir(null);
        setLanjut(null);
      }
    })();
  }, [api, cari, status]);

  useEffect(() => {
    const t = teks.trim();
    // Teks yang pasti bukan nomor pesanan tidak dikirim; petunjuk di bawah kotak menjelaskannya.
    if (t === cari || !cariNomorSah(t)) return undefined;
    const pewaktu = setTimeout(() => {
      setCari(t);
    }, jedaCari);
    return () => {
      clearTimeout(pewaktu);
    };
  }, [teks, cari, jedaCari]);

  const muatLagi = async (): Promise<void> => {
    if (lanjut === null || memuat) return;
    const nomor = urutan.current;
    setMemuat(true);
    setGalatLanjut(null);
    const h = await muat(lanjut);
    setMemuat(false);
    if (nomor !== urutan.current) return;
    if (h.ok) {
      setButir((lama) => [...(lama ?? []), ...h.data.items]);
      setLanjut(h.data.hasMore ? h.data.nextCursor : null);
      if (h.data.jumlah !== undefined) setJumlah(h.data.jumlah);
    } else if (adalahGalatAkses(h)) setGalat(h);
    else setGalatLanjut(h);
  };

  const hapusCari = (): void => {
    setTeks("");
    setCari("");
  };

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  return (
    <section aria-labelledby="judul-pesanan" className="kp-halaman">
      <KepalaHero ilustrasi="pesanan">
        <PageHeader
          title="Pesanan"
          titleId="judul-pesanan"
          description="Pantau pesanan layanan kesehatan untuk karyawan, mulai dari pembayaran sampai pelaksanaan."
          actions={
            <Link className="rs-btn rs-btn--primary" href={RUTE_BUAT_PESANAN} prefetch={false}>
              <Icon name="add" />
              Buat pesanan
            </Link>
          }
        />
      </KepalaHero>
      {galat === null ? null : <Alert variant="danger" title="Daftar pesanan tidak dapat dimuat">{galat.pesan}</Alert>}
      {butir === null && galat === null && !adaPesanan ? <Skeleton lines={4} /> : null}
      {butir !== null && butir.length === 0 && !adaPesanan ? (
        <div className="kp-panel">
          <EmptyState
            title="Belum ada pesanan"
            titleId="judul-pesanan-kosong"
            icon="receipt_long"
            description="Pesanan layanan untuk karyawan Anda akan tampil di sini beserta statusnya."
            action={
              <Link className="rs-btn rs-btn--secondary" href="/katalog" prefetch={false}>
                Lihat katalog
              </Link>
            }
          />
        </div>
      ) : null}
      {adaPesanan ? (
        <div className="kp-panel kp-panel--tabel">
          {jumlah === null ? null : (
            <div className="kp-toolbar kp-toolbar--status">
              <div className="kp-saring-undangan kp-saring-status" role="group" aria-label="Saring pesanan menurut status">
                {tabStatusPesanan(jumlah, status).map((t) => (
                  <button
                    key={t.kunci ?? "semua"}
                    type="button"
                    className="kp-saring-undangan__chip"
                    aria-pressed={status === t.kunci}
                    onClick={() => {
                      setStatus(t.kunci);
                    }}
                  >
                    <span>{t.label}</span>{" "}
                    <span className="kp-saring-undangan__jumlah">
                      {angka(t.jumlah)}
                      {" "}
                      <span className="rs-sr-only">pesanan</span>
                    </span>
                  </button>
                ))}
              </div>
            </div>
          )}
          <form
            role="search"
            aria-label="Cari pesanan"
            className="kp-toolbar"
            onSubmit={(e) => {
              e.preventDefault();
              const t = teks.trim();
              if (cariNomorSah(t)) setCari(t);
            }}
          >
            <div className="kp-cari">
              <Icon name="search" className="kp-cari__ikon" />
              <label htmlFor={idCari} className="rs-sr-only">
                Cari nomor pesanan
              </label>
              <input
                id={idCari}
                type="search"
                className="rs-field__input kp-cari__isian"
                placeholder="Cari nomor pesanan, mis. PK-261220-7K3QXP"
                autoComplete="off"
                spellCheck={false}
                maxLength={PANJANG_CARI_NOMOR_MAKS}
                value={teks}
                aria-invalid={teksSah ? undefined : true}
                aria-describedby={teksSah ? undefined : idPetunjuk}
                onChange={(e) => {
                  setTeks(e.target.value);
                }}
              />
            </div>
            {teksSah ? null : (
              <p id={idPetunjuk} className="kp-petunjuk-cari" role="status">
                Nomor pesanan hanya berisi huruf, angka, dan tanda hubung.
              </p>
            )}
          </form>
          {butir === null && galat === null ? (
            <div className="kp-panel__isi">
              <Skeleton lines={4} />
            </div>
          ) : null}
          {butir !== null && butir.length === 0 && cari !== "" ? (
            <EmptyState
              title="Tidak ada pesanan dengan nomor itu"
              titleId="judul-pesanan-tidak-cocok"
              icon="search"
              description={`${status === null ? "" : `Pencarian hanya di status ${labelStatusPesanan(status).label}. `}Periksa nomor di invoice atau email pesanan. Anda dapat mengetik sebagian nomor, misalnya 6 karakter terakhir.`}
              action={
                <Button variant="secondary" onClick={hapusCari}>
                  Hapus pencarian
                </Button>
              }
            />
          ) : null}
          {butir !== null && butir.length === 0 && cari === "" && status !== null ? (
            <EmptyState
              title={`Tidak ada pesanan ${labelStatusPesanan(status).label}`}
              titleId="judul-pesanan-status-kosong"
              icon="receipt_long"
              description="Pesanan dengan status ini akan tampil di sini. Pilih status lain untuk melihat pesanan lainnya."
              action={
                <Button
                  variant="secondary"
                  onClick={() => {
                    setStatus(null);
                  }}
                >
                  Lihat semua pesanan
                </Button>
              }
            />
          ) : null}
          {butir !== null && butir.length > 0 ? (
            <DataTable caption="Pesanan perusahaan Anda, terbaru di atas" className="kp-daftar-pesanan">
              <thead>
                <tr>
                  <th scope="col" className="kp-kol-lebar">
                    Nomor pesanan
                  </th>
                  <th scope="col">Layanan dan rekanan</th>
                  <th scope="col" className="kp-kol-lebar">
                    Pelaksanaan
                  </th>
                  <th scope="col" className="kp-kol-lebar">
                    Lokasi
                  </th>
                  <th scope="col" className="rs-dt__num kp-kol-lebar">
                    Jumlah peserta
                  </th>
                  <th scope="col" className="kp-kol-status kp-kol-lebar">
                    Status pesanan
                  </th>
                  <ChevronHeader />
                </tr>
              </thead>
              <tbody>
                {butir.map((p) => {
                  const s = labelStatusPesanan(p.status);
                  const nomor = nomorPesanan(p);
                  const tautan = (isi: string) => (
                    <Link className="kp-tautan-tabel" href={rutePesanan(p.corporate_order_id)} prefetch={false} data-row-link="">
                      {isi}
                    </Link>
                  );
                  return (
                    <ClickableRow key={p.corporate_order_id}>
                      {/* Tautan baris di nomor (mockup pesanan); pesanan lama tanpa nomor: tautan di nama layanan. */}
                      <td className="kp-nomor kp-kol-lebar">{nomor === null ? "-" : tautan(nomor)}</td>
                      <td>
                        <TwoLineCell
                          primary={
                            nomor === null ? (
                              tautan(p.service_name)
                            ) : (
                              <>
                                <span className="kp-lebar-saja">{p.service_name}</span>
                                {/* Ponsel: kolom nomor disembunyikan, jadi tautan tersembunyinya tidak dapat difokus; tautan ke
                                    detail pindah ke nama layanan (hanya satu dari keduanya tampil pada satu lebar layar). */}
                                <Link className="kp-tautan-tabel kp-ponsel-saja" href={rutePesanan(p.corporate_order_id)} prefetch={false}>
                                  {p.service_name}
                                </Link>
                              </>
                            )
                          }
                          secondary={p.partner_name}
                        />
                        {/* TD-853 ponsel (<600 px): nomor, pelaksanaan, status, peserta, dan lokasi di bawah nama layanan, bukan
                            kolom yang hanya tampil setelah gulir menyamping (pola Beranda, KEPUTUSAN-1882). */}
                        <span className="kp-pesanan-ponsel">
                          {nomor === null ? null : <span className="kp-nomor kp-pesanan-ponsel__nomor">{nomor}</span>}
                          <SelPelaksanaan status={p.status} mulai={p.schedule_starts_at} zona={p.schedule_time_zone} />
                          <StatusBadge tone={s.tone} label={s.label} />
                          <span className="kp-pesanan-ponsel__fakta">
                            {teksJumlahPeserta(p.participant_count)} · {labelLokasi(p.location_kind)}
                          </span>
                        </span>
                      </td>
                      <td className="kp-kol-lebar">
                        <SelPelaksanaan status={p.status} mulai={p.schedule_starts_at} zona={p.schedule_time_zone} />
                      </td>
                      <td className="kp-kol-lebar">
                        <span className="kp-sel-ikon">
                          <Icon name={p.location_kind === "onsite" ? "domain" : "location_on"} size={16} />
                          <span>{labelLokasi(p.location_kind)}</span>
                        </span>
                      </td>
                      <td className="rs-dt__num kp-kol-lebar">{teksJumlahPeserta(p.participant_count)}</td>
                      <td className="kp-kol-lebar">
                        <StatusBadge tone={s.tone} label={s.label} />
                      </td>
                      <ChevronCell />
                    </ClickableRow>
                  );
                })}
              </tbody>
            </DataTable>
          ) : null}
          {butir !== null && butir.length > 0 ? (
            <div className="kp-wizard__kaki-tabel kp-kaki-daftar">
              <span aria-live="polite">
                {cari !== "" ? (
                  <>
                    Menampilkan <strong>{angka(butir.length)}</strong> pesanan yang cocok
                  </>
                ) : jumlah === null ? (
                  <>
                    Menampilkan <strong>{angka(butir.length)}</strong> pesanan
                  </>
                ) : (
                  <>
                    Menampilkan <strong>1–{angka(butir.length)}</strong> dari{" "}
                    <strong>{angka(status === null ? jumlah.total : jumlah[status])}</strong> pesanan
                  </>
                )}
              </span>
              {lanjut === null ? null : (
                <Button variant="secondary" onClick={() => void muatLagi()} disabled={memuat}>
                  Muat lebih banyak
                </Button>
              )}
            </div>
          ) : null}
        </div>
      ) : null}
      {galatLanjut === null ? null : (
        <Alert variant="danger" title="Pesanan berikutnya tidak dapat dimuat">{galatLanjut.pesan}</Alert>
      )}
    </section>
  );
}
