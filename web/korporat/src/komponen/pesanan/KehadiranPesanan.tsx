"use client";

import { gabungHalaman } from "@rs/api-client";
import { Alert, Badge, Button, DataTable, EmptyState, Icon, type IconName, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { angka } from "../../lib/impor/model.ts";
import {
  KODE_KEHADIRAN_BELUM_TERSEDIA,
  buatKlienPesanan,
  type BerkasKehadiran,
  type DetailPesanan,
  type Gagal,
  type KlienPesanan,
  type PesertaKehadiran,
  type RekapKehadiran,
} from "../../lib/pesanan/klien.ts";
import { TEKS_PESERTA_TIDAK_TERDAFTAR, adaRekapKehadiran, labelStatusKehadiran, labelStatusPesanan } from "../../lib/pesanan/model.ts";
import { labelStatusUndangan } from "../../lib/pesanan/undangan.ts";
import { TabPesanan } from "./TabPesanan.tsx";

export interface KehadiranPesananProps {
  readonly csrfToken: string;
  /** ID pesanan dari URL (tidak dipercaya; server menjawab 404 untuk ID tidak sah, tidak ada, atau milik perusahaan lain). */
  readonly id: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPesanan;
  readonly arahkan?: (url: string) => void;
  readonly simpan?: (berkas: BerkasKehadiran) => void;
}

/** Menyimpan berkas lewat URL Blob sementara (pola unduh invoice). */
function simpanBawaan(berkas: BerkasKehadiran): void {
  const url = URL.createObjectURL(berkas.isi);
  const a = document.createElement("a");
  a.href = url;
  a.download = berkas.namaBerkas;
  a.rel = "noopener";
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => {
    URL.revokeObjectURL(url);
  }, 1_000);
}

interface UbinProps {
  readonly ikon: IconName;
  readonly nada: "hijau" | "jingga" | "amber";
  readonly label: string;
  readonly nilai: number;
  readonly total: number;
}

function Ubin({ ikon, nada, label, nilai, total }: UbinProps) {
  return (
    <li className={`kp-ubin kp-ubin--${nada}`}>
      <span className="kp-ubin__ikon">
        <Icon name={ikon} />
      </span>
      <div className="kp-ubin__isi">
        <p className="kp-ubin__label">{label}</p>
        <p className="kp-ubin__nilai">{angka(nilai)}</p>
        <p className="kp-ubin__detail">dari {angka(total)} peserta</p>
      </div>
    </li>
  );
}

/**
 * Tab Kehadiran detail pesanan (US-1912): jumlah hadir, tidak hadir, dan belum dicatat untuk seluruh pesanan, daftar
 * peserta dengan status undangan dan status kehadiran, serta unduhan CSV. Kehadiran dicatat klinik pelaksana atau tim
 * Ruang Sehat dari laporan klinik (KEPUTUSAN-1788). Tanpa nilai hasil, berkas hasil, atau catatan pemeriksa (AC2, AC5).
 * Hanya untuk pesanan Terjadwal atau Selesai; pesanan lain menampilkan penjelasan tanpa memanggil rekap. Peserta yang
 * datanya sudah dihapus atau dianonimkan tampil "Peserta tidak lagi terdaftar" tanpa nama dan nomor induk; status undangan
 * dan kehadirannya tetap terhitung (KEPUTUSAN-3106, TD-2081). Server sendiri tidak mengirim nama dan nomor induknya.
 */
export function KehadiranPesanan({ csrfToken, id, klien, arahkan, simpan }: KehadiranPesananProps) {
  const api = useMemo(() => klien ?? buatKlienPesanan(csrfToken), [klien, csrfToken]);
  const [detail, setDetail] = useState<DetailPesanan | null>(null);
  const [rekap, setRekap] = useState<RekapKehadiran | null>(null);
  const [butir, setButir] = useState<readonly PesertaKehadiran[]>([]);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [belumTersedia, setBelumTersedia] = useState(false);
  const [memuat, setMemuat] = useState(false);
  const [mengunduh, setMengunduh] = useState(false);
  const [galatUnduh, setGalatUnduh] = useState<Gagal | null>(null);

  useEffect(() => {
    void (async () => {
      const d = await api.detail(id);
      if (!d.ok) {
        setGalat(d);
        return;
      }
      setDetail(d.data);
      if (!adaRekapKehadiran(d.data.status)) {
        setBelumTersedia(true);
        return;
      }
      const r = await api.kehadiran(id);
      if (!r.ok) {
        if (r.kode === KODE_KEHADIRAN_BELUM_TERSEDIA) setBelumTersedia(true);
        else setGalat(r);
        return;
      }
      setRekap(r.data);
      setButir(r.data.items);
      setLanjut(r.data.has_more ? r.data.next_cursor : null);
    })();
  }, [api, id]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kembali = (
    <p className="kp-tautan-kembali">
      <Link href="/pesanan" prefetch={false}>
        Kembali ke daftar pesanan
      </Link>
    </p>
  );

  if (galat?.status === 404) {
    return (
      <section aria-labelledby="judul-tidak-ditemukan" className="kp-halaman">
        <PageHeader title="Data tidak ditemukan" titleId="judul-tidak-ditemukan" description="Halaman atau data ini tidak tersedia untuk akun Anda." />
        {kembali}
      </section>
    );
  }

  if (detail === null) {
    return (
      <section aria-labelledby="judul-kehadiran-pesanan" className="kp-halaman">
        <PageHeader title="Kehadiran peserta" titleId="judul-kehadiran-pesanan" />
        {galat === null ? <Skeleton lines={4} /> : <Alert variant="danger" title="Kehadiran tidak dapat dimuat">{galat.pesan}</Alert>}
        {kembali}
      </section>
    );
  }

  const muatLagi = async () => {
    if (lanjut === null || memuat) return;
    setMemuat(true);
    const h = await api.kehadiran(id, lanjut);
    setMemuat(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    // Jumlah selalu dari respons terbaru (seluruh pesanan), bukan dihitung dari halaman yang sudah dimuat.
    setRekap(h.data);
    // Peserta yang dihapus di tengah penelusuran muncul lagi tanpa nama; yang lama dibuang (TD-2321).
    setButir((b) => gabungHalaman(b, h.data.items, (p) => p.participant_id));
    setLanjut(h.data.has_more ? h.data.next_cursor : null);
  };

  const unduh = async () => {
    if (mengunduh) return;
    setMengunduh(true);
    setGalatUnduh(null);
    const h = await api.unduhKehadiran(id);
    setMengunduh(false);
    if (h.ok) (simpan ?? simpanBawaan)(h.data);
    else if (adalahGalatAkses(h)) setGalat(h);
    else setGalatUnduh(h);
  };

  const status = labelStatusPesanan(detail.status);
  return (
    <section aria-labelledby="judul-kehadiran-pesanan" className="kp-halaman">
      <PageHeader
        title={detail.service_name}
        titleId="judul-kehadiran-pesanan"
        badge={
          <p className="kp-baris-status">
            <span className="rs-sr-only">Status pesanan:</span>
            <Badge tone={status.tone}>{status.label}</Badge>
          </p>
        }
      />
      <TabPesanan id={detail.corporate_order_id} aktif="kehadiran" />
      {belumTersedia ? (
        <section aria-labelledby="judul-rekap-kehadiran" className="kp-panel">
          <h2 id="judul-rekap-kehadiran" className="rs-sr-only">
            Rekap kehadiran
          </h2>
          <EmptyState
            title="Rekap kehadiran belum tersedia"
            headingLevel={3}
            icon="schedule"
            description="Kehadiran peserta tampil di sini setelah pesanan terjadwal. Klinik pelaksana mencatatnya pada hari pemeriksaan."
          />
        </section>
      ) : (
        <section aria-labelledby="judul-rekap-kehadiran" className="kp-panel">
          <div className="kp-panel__kepala">
            <h2 id="judul-rekap-kehadiran">Rekap kehadiran</h2>
            {rekap === null ? null : (
              <Button variant="secondary" loading={mengunduh} loadingLabel="Menyiapkan berkas..." onClick={() => void unduh()}>
                <Icon name="download" />
                Unduh CSV
              </Button>
            )}
          </div>
          <p className="kp-catatan">
            Kehadiran dicatat oleh klinik pelaksana, atau oleh tim Ruang Sehat dari laporan klinik. Hadir berarti peserta
            datang dan pemeriksaan dimulai pada hari layanan. Hasil pemeriksaan tidak ditampilkan di sini.
          </p>
          {galat === null ? null : <Alert variant="danger" title="Kehadiran tidak dapat dimuat">{galat.pesan}</Alert>}
          {galatUnduh === null ? null : (
            <Alert variant="danger" title="Berkas tidak dapat diunduh">
              {galatUnduh.pesan}
            </Alert>
          )}
          {rekap === null ? (
            galat === null ? <Skeleton lines={4} /> : null
          ) : (
            <>
              <ul className="kp-ubin-grid kp-ubin-grid--3" aria-label="Jumlah peserta per status kehadiran">
                <Ubin ikon="check" nada="hijau" label="Hadir" nilai={rekap.counts.attended} total={rekap.counts.total} />
                <Ubin ikon="close" nada="jingga" label="Tidak hadir" nilai={rekap.counts.absent} total={rekap.counts.total} />
                <Ubin
                  ikon="schedule"
                  nada="amber"
                  label="Belum dicatat"
                  nilai={rekap.counts.not_recorded}
                  total={rekap.counts.total}
                />
              </ul>
              {butir.length === 0 ? (
                <EmptyState
                  title="Belum ada daftar peserta"
                  headingLevel={3}
                  icon="group"
                  description="Pesanan ini dibuat sebelum peserta dipilih lewat grup, sehingga tidak memiliki daftar peserta."
                />
              ) : (
                <>
                  {/* TD-1020: di bawah 600 px tabel dua kolom (Nama, Kehadiran); nomor induk dan undangan berlabel di bawah
                      nama (pola KEPUTUSAN-1882/1991), tanpa gulir menyamping yang memotong kolom Undangan. */}
                  <DataTable caption="Kehadiran peserta" className="rs-tabel-ringkas kp-tabel-ringkas">
                    <thead>
                      <tr>
                        <th scope="col">Nama</th>
                        <th scope="col" className="rs-kol-lebar">
                          Nomor induk karyawan
                        </th>
                        <th scope="col" className="rs-kol-lebar">
                          Undangan
                        </th>
                        <th scope="col">Kehadiran</th>
                      </tr>
                    </thead>
                    <tbody>
                      {butir.map((p) => {
                        const u = labelStatusUndangan(p.invitation.status);
                        const k = labelStatusKehadiran(p.attendance_status);
                        const terdaftar = p.registered && p.full_name !== null;
                        const nomorInduk = terdaftar ? p.employee_number : null;
                        return (
                          <tr key={p.participant_id}>
                            <th scope="row">
                              {terdaftar ? <span>{p.full_name}</span> : <span className="kp-tanpa-nilai">{TEKS_PESERTA_TIDAK_TERDAFTAR}</span>}
                              <dl className="rs-ringkas-ponsel">
                                <div>
                                  <dt>Nomor induk</dt>
                                  <dd>{nomorInduk ?? "-"}</dd>
                                </div>
                                <div>
                                  <dt>Undangan</dt>
                                  <dd>
                                    <Badge tone={u.tone}>{u.label}</Badge>
                                  </dd>
                                </div>
                              </dl>
                            </th>
                            <td className="rs-kol-lebar">{nomorInduk ?? <span className="kp-tanpa-nilai">-</span>}</td>
                            <td className="rs-kol-lebar">
                              <Badge tone={u.tone}>{u.label}</Badge>
                            </td>
                            <td>
                              <Badge tone={k.tone}>{k.label}</Badge>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </DataTable>
                  <div className="kp-wizard__kaki-tabel">
                    <span>
                      Menampilkan {angka(butir.length)} dari <strong>{angka(rekap.counts.total)}</strong> peserta
                    </span>
                    {lanjut === null ? null : (
                      <Button variant="text" loading={memuat} onClick={() => void muatLagi()}>
                        Tampilkan lebih banyak
                      </Button>
                    )}
                  </div>
                </>
              )}
            </>
          )}
        </section>
      )}
      {kembali}
    </section>
  );
}
