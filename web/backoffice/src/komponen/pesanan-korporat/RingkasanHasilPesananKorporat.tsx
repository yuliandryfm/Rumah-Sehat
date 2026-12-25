"use client";

import { Alert, Button, DataTable, Select } from "@rs/ui";
import { useCallback, useEffect, useRef, useState } from "react";
import type {
  DaftarKehadiran,
  Gagal,
  KesimpulanHasil,
  KlienPesananKorporat,
  PesertaKehadiran,
} from "../../lib/pesanan-korporat/klien.ts";
import { labelKesimpulanHasil, PILIHAN_KESIMPULAN_HASIL } from "../../lib/pesanan-korporat/model.ts";
import { KonfirmasiAksi } from "../pemulihan/KonfirmasiAksi.tsx";
import { RingkasPonsel } from "../RingkasPonsel.tsx";

/** Batas catatan per permintaan (server: 1-50). */
const MAKS_PER_KIRIM = 50;

const OPSI = [{ value: "", label: "Belum dipilih" }, ...PILIHAN_KESIMPULAN_HASIL] as const;

export interface RingkasanHasilPesananKorporatProps {
  readonly klien: KlienPesananKorporat;
  readonly pesananId: string;
}

const adalahKesimpulan = (v: string): v is KesimpulanHasil => PILIHAN_KESIMPULAN_HASIL.some((p) => p.value === v);

/**
 * Pencatatan ringkasan hasil peserta dari laporan klinik pelaksana yang belum terintegrasi (US-1914, KEPUTUSAN-2600)
 * untuk Layanan Pelanggan. Hanya menulis (AC4): kesimpulan yang sudah tercatat tidak ditampilkan dan tidak dibaca dari
 * server; memilih lagi menggantikan yang berlaku. Daftar peserta memakai daftar kehadiran pesanan (`participant_ref`).
 * Sebelum disimpan, pilihan ditinjau di panel konfirmasi karena ringkasan menyangkut data kesehatan. Aturan status dan
 * hari pelaksanaan (`3292`, `3293`) tetap di server.
 */
export function RingkasanHasilPesananKorporat({ klien, pesananId }: RingkasanHasilPesananKorporatProps) {
  const [daftar, setDaftar] = useState<DaftarKehadiran | null>(null);
  const [butir, setButir] = useState<readonly PesertaKehadiran[]>([]);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [draf, setDraf] = useState<Readonly<Record<string, KesimpulanHasil>>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatSimpan, setGalatSimpan] = useState<Gagal | null>(null);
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
  }, [klien, pesananId]);

  useEffect(() => {
    void muat();
  }, [muat]);

  const muatLagi = async (): Promise<void> => {
    if (lanjut === null || sibuk) return;
    setSibuk(true);
    const h = await klien.kehadiran(pesananId, lanjut);
    setSibuk(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setButir((b) => [...b, ...h.data.items]);
    setLanjut(h.data.has_more ? h.data.next_cursor : null);
  };

  const pilih = (ref: string, nilai: string): void => {
    setInfo(null);
    setGalatSimpan(null);
    setTinjau(false);
    setDraf((d) => {
      const lain = Object.fromEntries(Object.entries(d).filter(([r]) => r !== ref));
      return adalahKesimpulan(nilai) ? { ...lain, [ref]: nilai } : lain;
    });
  };

  const perubahan = butir
    .map((p) => ({ peserta: p, kesimpulan: draf[p.participant_ref] }))
    .filter((x): x is { peserta: PesertaKehadiran; kesimpulan: KesimpulanHasil } => x.kesimpulan !== undefined);

  const simpan = async (): Promise<void> => {
    if (perubahan.length === 0 || sibuk) return;
    setSibuk(true);
    setGalatSimpan(null);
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
        setGalatSimpan(h);
        // Kelompok yang sudah tersimpan tidak dikirim ulang.
        const sudah = new Set(perubahan.slice(0, i).map((x) => x.peserta.participant_ref));
        setDraf((d) => Object.fromEntries(Object.entries(d).filter(([r]) => !sudah.has(r))));
        if (dicatat > 0) setInfo(`${String(dicatat)} peserta pertama sudah tersimpan; sisanya belum.`);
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
        {galat.pesan}
      </Alert>
    );
  }

  const ringkasPilihan = PILIHAN_KESIMPULAN_HASIL.map((p) => ({
    label: p.label,
    n: perubahan.filter((x) => x.kesimpulan === p.value).length,
  })).filter((x) => x.n > 0);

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
            Kesimpulan yang sudah tercatat tidak ditampilkan di sini. Memilih lagi untuk peserta yang sama menggantikan kesimpulan yang berlaku.
          </p>
          {daftar.recordable ? null : (
            <Alert variant="info" title="Ringkasan belum dapat dicatat">
              Ringkasan hasil dapat dicatat mulai hari pelaksanaan pesanan.
            </Alert>
          )}
          {info === null ? null : (
            <Alert variant="success" title="Ringkasan tersimpan">
              {info}
            </Alert>
          )}
          {galatSimpan === null ? null : (
            <Alert variant="danger" title="Ringkasan tidak tersimpan">
              {galatSimpan.pesan}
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
                      <Select
                        aria-label={`Kesimpulan ${p.full_name}`}
                        options={OPSI}
                        value={draf[p.participant_ref] ?? ""}
                        disabled={!daftar.recordable || sibuk}
                        onChange={(v) => {
                          pilih(p.participant_ref, v);
                        }}
                      />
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
            {daftar.recordable ? (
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
