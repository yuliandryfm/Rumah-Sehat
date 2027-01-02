"use client";

import { gabungHalaman } from "@rs/api-client";
import { Alert, Button, DataTable, Select, RingkasPonsel } from "@rs/ui";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  KODE_ISIAN_TIDAK_HADIR,
  type DaftarKehadiran,
  type Gagal,
  type KesimpulanHasil,
  type KlienPesananKorporat,
  type PesertaKehadiran,
} from "../../lib/pesanan-korporat/klien.ts";
import { labelKesimpulanHasil, PILIHAN_KESIMPULAN_HASIL } from "../../lib/pesanan-korporat/model.ts";
import { KonfirmasiAksi } from "../pemulihan/KonfirmasiAksi.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

/** Batas catatan per permintaan (server: 1-50). */
const MAKS_PER_KIRIM = 50;

const OPSI = [{ value: "", label: "Belum dipilih" }, ...PILIHAN_KESIMPULAN_HASIL] as const;

export interface RingkasanHasilPesananKorporatProps {
  readonly klien: KlienPesananKorporat;
  readonly pesananId: string;
  /** Naik setiap kehadiran tersimpan di panel Kehadiran: daftar dimuat ulang supaya peserta yang baru Hadir dapat dipilih. */
  readonly versiKehadiran?: number;
}

const adalahKesimpulan = (v: string): v is KesimpulanHasil => PILIHAN_KESIMPULAN_HASIL.some((p) => p.value === v);

/** KEPUTUSAN-2813: kesimpulan hanya untuk peserta yang kehadiran berlakunya Hadir. */
const hadir = (p: PesertaKehadiran): boolean => p.attendance_status === "attended";

/** Teks pengganti pilihan untuk peserta yang belum dapat diberi kesimpulan. */
const sebabTidakDapat = (p: PesertaKehadiran): string => (p.attendance_status === "absent" ? "Tidak hadir" : "Kehadiran belum dicatat");

/** Rujukan peserta di kelompok `kirim` yang ditolak server karena tidak tercatat Hadir (galat per catatan `422`). */
function tidakHadirDari(galat: Gagal, kirim: readonly string[]): readonly string[] {
  const kode = galat.kodeIsian ?? {};
  return kirim.filter((_, i) => kode[`records[${String(i)}].participant_ref`] === KODE_ISIAN_TIDAK_HADIR);
}

/**
 * Pencatatan ringkasan hasil peserta dari laporan klinik pelaksana yang belum terintegrasi (US-1914, KEPUTUSAN-2600)
 * untuk Layanan Pelanggan. Hanya menulis (AC4): kesimpulan yang sudah tercatat tidak ditampilkan dan tidak dibaca dari
 * server; memilih lagi menggantikan yang berlaku. Daftar peserta memakai daftar kehadiran pesanan (`participant_ref`);
 * pilihan kesimpulan hanya untuk peserta yang tercatat Hadir (KEPUTUSAN-2813), peserta lain menampilkan sebabnya.
 * Sebelum disimpan, pilihan ditinjau di panel konfirmasi karena ringkasan menyangkut data kesehatan. Aturan status, hari
 * pelaksanaan (`3292`, `3293`), dan syarat Hadir (`422` `not_attended`) tetap di server. Sebelum hari pelaksanaan jadwal
 * berlaku (jadwal diundur sesudah sebagian peserta hadir), peserta yang sudah tercatat Hadir tetap dapat diberi
 * kesimpulan (KEPUTUSAN-4032); panel hanya menyatakan "belum dapat dicatat" bila belum ada peserta Hadir. Ada tidaknya
 * peserta Hadir dinilai dari hitungan server untuk seluruh pesanan (`counts.attended`), bukan dari halaman yang sudah
 * dimuat (TD-2897).
 */
export function RingkasanHasilPesananKorporat({ klien, pesananId, versiKehadiran = 0 }: RingkasanHasilPesananKorporatProps) {
  const [daftar, setDaftar] = useState<DaftarKehadiran | null>(null);
  const [butir, setButir] = useState<readonly PesertaKehadiran[]>([]);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [draf, setDraf] = useState<Readonly<Record<string, KesimpulanHasil>>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatSimpan, setGalatSimpan] = useState<Gagal | null>(null);
  /** Nama peserta yang ditolak server karena tidak (lagi) tercatat Hadir. */
  const [ditolak, setDitolak] = useState<readonly string[]>([]);
  const [info, setInfo] = useState<string | null>(null);
  const [tinjau, setTinjau] = useState(false);
  const [sibuk, setSibuk] = useState(false);
  const pemicu = useRef<HTMLButtonElement | null>(null);

  const muat = useCallback(async () => {
    const h = await klien.kehadiran(pesananId);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    setDaftar(h.data);
    setButir(h.data.items);
    setLanjut(h.data.has_more ? h.data.next_cursor : null);
    // Pilihan untuk peserta yang kehadirannya tidak lagi Hadir dibuang (tidak dapat dikirim).
    const tetap = new Set(h.data.items.filter(hadir).map((p) => p.participant_ref));
    setDraf((d) => Object.fromEntries(Object.entries(d).filter(([r]) => tetap.has(r))));
  }, [klien, pesananId]);

  useEffect(() => {
    void muat();
  }, [muat, versiKehadiran]);

  const muatLagi = async (): Promise<void> => {
    if (lanjut === null || sibuk) return;
    setSibuk(true);
    const h = await klien.kehadiran(pesananId, lanjut);
    setSibuk(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    // Peserta yang dihapus di tengah penelusuran muncul lagi tanpa nama; yang lama dibuang (TD-2321).
    // Hitungan seluruh pesanan ikut diperbarui dari halaman terbaru (TD-2897, review bo37).
    setDaftar(h.data);
    setButir((b) => gabungHalaman(b, h.data.items, (p) => p.participant_ref));
    setLanjut(h.data.has_more ? h.data.next_cursor : null);
  };

  const pilih = (ref: string, nilai: string): void => {
    setInfo(null);
    setGalatSimpan(null);
    setDitolak([]);
    setTinjau(false);
    setDraf((d) => {
      const lain = Object.fromEntries(Object.entries(d).filter(([r]) => r !== ref));
      return adalahKesimpulan(nilai) ? { ...lain, [ref]: nilai } : lain;
    });
  };

  const perubahan = butir
    .filter(hadir)
    .map((p) => ({ peserta: p, kesimpulan: draf[p.participant_ref] }))
    .filter((x): x is { peserta: PesertaKehadiran; kesimpulan: KesimpulanHasil } => x.kesimpulan !== undefined);

  const simpan = async (): Promise<void> => {
    if (perubahan.length === 0 || sibuk) return;
    setSibuk(true);
    setGalatSimpan(null);
    setDitolak([]);
    let dicatat = 0;
    for (let i = 0; i < perubahan.length; i += MAKS_PER_KIRIM) {
      const kirim = perubahan.slice(i, i + MAKS_PER_KIRIM);
      const h = await klien.catatRingkasan(
        pesananId,
        kirim.map((x) => ({ participant_ref: x.peserta.participant_ref, conclusion: x.kesimpulan })),
      );
      if (!h.ok) {
        setSibuk(false);
        setTinjau(false);
        // Kelompok yang sudah tersimpan tidak dikirim ulang.
        const sudah = new Set(perubahan.slice(0, i).map((x) => x.peserta.participant_ref));
        setDraf((d) => Object.fromEntries(Object.entries(d).filter(([r]) => !sudah.has(r))));
        if (dicatat > 0) setInfo(`${String(dicatat)} peserta pertama sudah tersimpan; sisanya belum.`);
        const tolak = new Set(
          tidakHadirDari(
            h,
            kirim.map((x) => x.peserta.participant_ref),
          ),
        );
        if (tolak.size > 0) {
          // Kehadiran berubah sejak daftar dimuat (dikoreksi di tempat lain): tampilkan nama, muat ulang daftar.
          setDitolak(kirim.filter((x) => tolak.has(x.peserta.participant_ref)).map((x) => x.peserta.full_name));
          await muat();
        } else {
          setGalatSimpan(h);
        }
        return;
      }
      dicatat += h.data.recorded_count;
    }
    setSibuk(false);
    setTinjau(false);
    setDraf({});
    setInfo(`Ringkasan ${String(dicatat)} peserta tersimpan. HR melihatnya hanya untuk peserta yang menyetujui berbagi.`);
  };

  if (galat !== null && daftar === null) {
    return (
      <Alert variant="danger" title="Peserta untuk ringkasan hasil gagal dimuat">
        <PesanGalat galat={galat} />
      </Alert>
    );
  }

  const ringkasPilihan = PILIHAN_KESIMPULAN_HASIL.map((p) => ({
    label: p.label,
    n: perubahan.filter((x) => x.kesimpulan === p.value).length,
  })).filter((x) => x.n > 0);
  // Seluruh pesanan, bukan hanya halaman yang sudah dimuat (TD-2897).
  const adaHadir = (daftar?.counts.attended ?? 0) > 0 || butir.some(hadir);
  const tanpaHadir = butir.length > 0 && !adaHadir;
  const hadirBelumDimuat = adaHadir && lanjut !== null && !butir.some(hadir);

  return (
    <section className="bo-panel" aria-labelledby="judul-ringkasan-hasil-bo">
      <h2 id="judul-ringkasan-hasil-bo">Ringkasan hasil peserta</h2>
      {daftar === null ? (
        <p className="bo-sub">Memuat peserta...</p>
      ) : (
        <>
          <p className="bo-sub">
            Catat kesimpulan kelaikan dari laporan klinik pelaksana, sesuai yang ditetapkan dokter pemeriksa. Tanpa diagnosis dan tanpa nilai lab. HR
            hanya melihatnya untuk peserta yang menyetujui berbagi.
          </p>
          <p className="bo-sub">
            Kesimpulan hanya dapat dicatat untuk peserta yang tercatat Hadir. Untuk peserta lain, catat kehadirannya lebih dulu di panel Kehadiran peserta.
          </p>
          <p className="bo-sub">
            Kesimpulan yang sudah tercatat tidak ditampilkan di sini. Memilih lagi untuk peserta yang sama menggantikan kesimpulan yang berlaku.
          </p>
          {hadirBelumDimuat ? (
            <Alert variant="info" title="Peserta Hadir ada di halaman berikutnya">
              Pilih Tampilkan lebih banyak untuk menemukan peserta yang tercatat Hadir.
            </Alert>
          ) : null}
          {daftar.recordable || adaHadir ? null : (
            <Alert variant="info" title="Ringkasan belum dapat dicatat">
              Ringkasan hasil dapat dicatat mulai hari pelaksanaan pesanan.
            </Alert>
          )}
          {daftar.recordable && tanpaHadir ? (
            <Alert variant="info" title="Belum ada peserta yang tercatat Hadir">
              Catat kehadiran peserta dari laporan klinik di panel Kehadiran peserta, lalu kembali ke sini.
            </Alert>
          ) : null}
          {info === null ? null : (
            <Alert variant="success" title="Ringkasan tersimpan">
              {info}
            </Alert>
          )}
          {ditolak.length === 0 ? null : (
            <Alert variant="danger" title="Ringkasan tidak tersimpan">
              {`Peserta berikut tidak lagi tercatat Hadir, jadi kesimpulannya tidak dapat dicatat: ${ditolak.join(", ")}. Daftar sudah dimuat ulang; periksa kehadirannya, lalu tinjau lagi.`}
            </Alert>
          )}
          {galatSimpan === null ? null : (
            <Alert variant="danger" title="Ringkasan tidak tersimpan">
              <PesanGalat galat={galatSimpan} />
            </Alert>
          )}
          {butir.length === 0 ? (
            <p className="bo-sub">Pesanan ini tidak memiliki daftar peserta.</p>
          ) : (
            <DataTable caption="Ringkasan hasil peserta" className="rs-tabel-ringkas">
              <thead>
                <tr>
                  <th scope="col">Peserta</th>
                  <th scope="col" className="rs-kol-lebar">
                    Nomor induk karyawan
                  </th>
                  <th scope="col">Kesimpulan</th>
                </tr>
              </thead>
              <tbody>
                {butir.map((p) => (
                  <tr key={p.participant_ref}>
                    <th scope="row" className="rs-sel-utama">
                      {p.full_name}
                      <RingkasPonsel butir={[{ label: "NIK", nilai: p.employee_number ?? "-" }]} />
                    </th>
                    <td className="rs-kol-lebar">{p.employee_number ?? "-"}</td>
                    <td>
                      {hadir(p) ? (
                        <Select
                          aria-label={`Kesimpulan ${p.full_name}`}
                          options={OPSI}
                          value={draf[p.participant_ref] ?? ""}
                          disabled={sibuk}
                          onChange={(v) => {
                            pilih(p.participant_ref, v);
                          }}
                        />
                      ) : (
                        <span className="bo-sub-sel">
                          {sebabTidakDapat(p)}
                          <span className="rs-sr-only">: kesimpulan tidak dapat dicatat</span>
                        </span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </DataTable>
          )}
          {tinjau && perubahan.length > 0 ? (
            <KonfirmasiAksi
              judul="Catat ringkasan hasil ini?"
              labelAksi="Catat ringkasan"
              varian="primary"
              sibuk={sibuk}
              onBatal={() => {
                setTinjau(false);
                pemicu.current?.focus();
              }}
              onKirim={() => void simpan()}
            >
              <p>
                {`Kesimpulan untuk ${String(perubahan.length)} peserta: ${ringkasPilihan.map((x) => `${x.label} ${String(x.n)}`).join(" · ")}. Kesimpulan yang sudah ada untuk peserta ini diganti. Ringkasan menyangkut data kesehatan dan tidak ditampilkan lagi di Back Office.`}
              </p>
              <ul aria-label="Kesimpulan yang akan dicatat">
                {perubahan.map((x) => (
                  <li key={x.peserta.participant_ref}>{`${x.peserta.full_name}: ${labelKesimpulanHasil(x.kesimpulan)}`}</li>
                ))}
              </ul>
            </KonfirmasiAksi>
          ) : null}
          <div className="bo-aksi">
            {lanjut === null ? null : (
              <Button variant="text" loading={sibuk} onClick={() => void muatLagi()}>
                Tampilkan lebih banyak
              </Button>
            )}
            {(daftar.recordable && !tanpaHadir) || (!daftar.recordable && adaHadir) ? (
              <Button
                disabled={perubahan.length === 0 || sibuk}
                onClick={(e) => {
                  pemicu.current = e.currentTarget;
                  setTinjau(true);
                }}
              >
                {perubahan.length === 0 ? "Tinjau ringkasan" : `Tinjau ringkasan (${String(perubahan.length)})`}
              </Button>
            ) : null}
          </div>
        </>
      )}
    </section>
  );
}
