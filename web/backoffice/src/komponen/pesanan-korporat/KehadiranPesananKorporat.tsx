"use client";

import { gabungHalaman } from "@rs/api-client";
import { Alert, Badge, Button, DataTable, Select } from "@rs/ui";
import { useCallback, useEffect, useState } from "react";
import type {
  DaftarKehadiran,
  Gagal,
  KlienPesananKorporat,
  PesertaKehadiran,
  StatusCatatKehadiran,
} from "../../lib/pesanan-korporat/klien.ts";
import { labelPencatatKehadiran, labelStatusKehadiran } from "../../lib/pesanan-korporat/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { RingkasPonsel } from "../RingkasPonsel.tsx";

/** Batas catatan per permintaan (server: 1-100). */
const MAKS_PER_KIRIM = 100;

const PILIHAN = [
  { value: "", label: "Belum dicatat" },
  { value: "attended", label: "Hadir" },
  { value: "absent", label: "Tidak hadir" },
] as const;

export interface KehadiranPesananKorporatProps {
  readonly klien: KlienPesananKorporat;
  readonly pesananId: string;
  /** Dipanggil sesudah kehadiran tersimpan (panel ringkasan hasil hanya menawarkan peserta Hadir, KEPUTUSAN-2813). */
  readonly onTersimpan?: () => void;
}

/** Tanggal lahir `YYYY-MM-DD` sebagai `DD/MM/YYYY` (data pencocokan laporan klinik). */
const tanggalLahir = (iso: string): string => {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  return m === null ? iso : `${m[3] ?? ""}/${m[2] ?? ""}/${m[1] ?? ""}`;
};

/**
 * Pencatatan kehadiran peserta dari laporan klinik pelaksana yang belum terintegrasi (US-1912, KEPUTUSAN-1788) untuk
 * Layanan Pelanggan. Hanya perubahan yang dikirim; status sama tidak ditulis ulang, koreksi menjadi catatan baru di
 * server. Kehadiran yang dikirim sistem klinik tampil dengan pencatatnya. Mulai hari pelaksanaan saja (server `3291`).
 */
export function KehadiranPesananKorporat({ klien, pesananId, onTersimpan }: KehadiranPesananKorporatProps) {
  const [daftar, setDaftar] = useState<DaftarKehadiran | null>(null);
  const [butir, setButir] = useState<readonly PesertaKehadiran[]>([]);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [draf, setDraf] = useState<Readonly<Record<string, StatusCatatKehadiran>>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatSimpan, setGalatSimpan] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);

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
    setDaftar(h.data);
    // Peserta yang dihapus di tengah penelusuran muncul lagi tanpa nama; yang lama dibuang (TD-2321).
    setButir((b) => gabungHalaman(b, h.data.items, (p) => p.participant_ref));
    setLanjut(h.data.has_more ? h.data.next_cursor : null);
  };

  const pilih = (p: PesertaKehadiran, nilai: string): void => {
    setInfo(null);
    setGalatSimpan(null);
    setDraf((d) => {
      const lain = Object.fromEntries(Object.entries(d).filter(([ref]) => ref !== p.participant_ref));
      return (nilai === "attended" || nilai === "absent") && nilai !== p.attendance_status
        ? { ...lain, [p.participant_ref]: nilai }
        : lain;
    });
  };

  const perubahan = Object.entries(draf).map(([participant_ref, status]) => ({ participant_ref, status }));

  const simpan = async (): Promise<void> => {
    if (perubahan.length === 0 || sibuk) return;
    setSibuk(true);
    setGalatSimpan(null);
    let dicatat = 0;
    for (let i = 0; i < perubahan.length; i += MAKS_PER_KIRIM) {
      const h = await klien.catatKehadiran(pesananId, perubahan.slice(i, i + MAKS_PER_KIRIM));
      if (!h.ok) {
        setSibuk(false);
        setGalatSimpan(h);
        await muat();
        // Kelompok sebelumnya mungkin sudah tersimpan.
        if (dicatat > 0) onTersimpan?.();
        return;
      }
      dicatat += h.data.recorded_count;
    }
    setSibuk(false);
    setDraf({});
    setInfo(`Kehadiran ${String(dicatat)} peserta tersimpan. HR melihat rekap terbaru di Web Korporat.`);
    await muat();
    onTersimpan?.();
  };

  if (galat !== null && daftar === null) {
    return (
      <Alert variant="danger" title="Kehadiran gagal dimuat">
        {galat.pesan}
      </Alert>
    );
  }

  return (
    <section className="bo-panel" aria-labelledby="judul-kehadiran-bo">
      <h2 id="judul-kehadiran-bo">Kehadiran peserta</h2>
      {daftar === null ? (
        <p className="bo-sub">Memuat kehadiran...</p>
      ) : (
        <>
          <p className="bo-sub">
            {`Hadir ${String(daftar.counts.attended)} · Tidak hadir ${String(daftar.counts.absent)} · Belum dicatat ${String(daftar.counts.not_recorded)} dari ${String(daftar.counts.total)} peserta.`}
          </p>
          <p className="bo-sub">
            Catat dari laporan klinik pelaksana. Hadir berarti peserta datang dan pemeriksaan dimulai pada hari layanan. Koreksi disimpan sebagai catatan baru.
          </p>
          {daftar.recordable ? null : (
            <Alert variant="info" title="Belum hari pelaksanaan">
              Kehadiran dapat dicatat mulai hari pelaksanaan pesanan.
            </Alert>
          )}
          {info === null ? null : (
            <Alert variant="success" title="Kehadiran tersimpan">
              {info}
            </Alert>
          )}
          {galatSimpan === null ? null : (
            <Alert variant="danger" title="Kehadiran tidak tersimpan">
              {galatSimpan.pesan}
            </Alert>
          )}
          {butir.length === 0 ? (
            <p className="bo-sub">Pesanan ini tidak memiliki daftar peserta.</p>
          ) : (
            <DataTable caption="Kehadiran peserta" className="rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah bo-tabel-isian">
              <thead>
                <tr>
                  <th scope="col">Peserta</th>
                  <th scope="col" className="rs-kol-lebar">
                    Nomor induk karyawan
                  </th>
                  <th scope="col">Tercatat</th>
                  <th scope="col">Catat kehadiran</th>
                </tr>
              </thead>
              <tbody>
                {butir.map((p) => {
                  const k = labelStatusKehadiran(p.attendance_status);
                  const nilai = draf[p.participant_ref] ?? (p.attendance_status === "not_recorded" ? "" : p.attendance_status);
                  const idPilih = `kehadiran-${p.participant_ref}`;
                  return (
                    <tr key={p.participant_ref}>
                      <th scope="row" className="rs-sel-utama">
                        {p.full_name}
                        <span className="bo-sub">Lahir {tanggalLahir(p.birth_date)}</span>
                        <RingkasPonsel butir={[{ label: "Nomor induk karyawan", nilai: p.employee_number ?? "-", penuh: true }]} />
                      </th>
                      <td className="rs-kol-lebar">{p.employee_number ?? "-"}</td>
                      <td className="rs-sel-status">
                        <Badge tone={k.tone}>{k.label}</Badge>
                        {p.recorded_at === null ? null : (
                          <span className="bo-sub">
                            {labelPencatatKehadiran(p.recorded_by)} · {formatWib(p.recorded_at)}
                          </span>
                        )}
                      </td>
                      <td className="rs-sel-aksi">
                        {/* Judul kolom tersembunyi di ponsel: label tampak untuk isian (nama aksesibel tetap aria-label). */}
                        <label className="bo-label-ponsel" htmlFor={idPilih}>
                          Kehadiran
                        </label>
                        <Select
                          id={idPilih}
                          aria-label={`Kehadiran ${p.full_name}`}
                          options={PILIHAN.filter((o) => o.value !== "" || p.attendance_status === "not_recorded")}
                          value={nilai}
                          disabled={!daftar.recordable || sibuk}
                          onChange={(v) => {
                            pilih(p, v);
                          }}
                        />
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </DataTable>
          )}
          <div className="bo-aksi">
            {lanjut === null ? null : (
              <Button variant="text" loading={sibuk} onClick={() => void muatLagi()}>
                Tampilkan lebih banyak
              </Button>
            )}
            {daftar.recordable ? (
              <Button loading={sibuk} disabled={perubahan.length === 0} onClick={() => void simpan()}>
                {perubahan.length === 0 ? "Simpan kehadiran" : `Simpan kehadiran (${String(perubahan.length)})`}
              </Button>
            ) : null}
          </div>
        </>
      )}
    </section>
  );
}
