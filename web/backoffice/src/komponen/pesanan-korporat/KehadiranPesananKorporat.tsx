"use client";

import { gabungHalaman } from "@rs/api-client";
import { Alert, Badge, Button, Checkbox, DataTable, Select, RingkasPonsel } from "@rs/ui";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  KODE_ISIAN_IDENTITAS_TANPA_HADIR,
  type CatatanKehadiran,
  type DaftarKehadiran,
  type Gagal,
  type KlienPesananKorporat,
  type PesertaKehadiran,
  type StatusCatatKehadiran,
} from "../../lib/pesanan-korporat/klien.ts";
import { labelPencatatKehadiran, labelStatusKehadiran } from "../../lib/pesanan-korporat/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { KonfirmasiAksi } from "../pemulihan/KonfirmasiAksi.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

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

/** Perubahan yang belum disimpan untuk satu peserta: status dan centang "Identitas dicocokkan". */
interface DrafKehadiran {
  readonly status: StatusCatatKehadiran;
  readonly identitas: boolean;
}

/** Keadaan yang tampil untuk satu baris: draf bila ada, selain itu catatan berlaku dari server. */
function efektif(p: PesertaKehadiran, d: DrafKehadiran | undefined): { readonly status: string; readonly identitas: boolean } {
  return d ?? { status: p.attendance_status, identitas: p.identity_confirmed };
}

/**
 * Nama peserta yang centang identitasnya ditolak server karena tidak Hadir (`422` `records[i].identity_confirmed`
 * `requires_attended`, mis. kehadirannya dikoreksi di tempat lain); indeks mengikuti kelompok yang dikirim.
 */
function identitasDitolak(galat: Gagal, kirim: readonly CatatanKehadiran[], nama: ReadonlyMap<string, string>): readonly string[] {
  const kode = galat.kodeIsian ?? {};
  return kirim
    .filter((_, i) => kode[`records[${String(i)}].identity_confirmed`] === KODE_ISIAN_IDENTITAS_TANPA_HADIR)
    .map((c) => nama.get(c.participant_ref) ?? "peserta");
}

/** Tanggal lahir `YYYY-MM-DD` sebagai `DD/MM/YYYY` (data pencocokan laporan klinik). */
const tanggalLahir = (iso: string): string => {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  return m === null ? iso : `${m[3] ?? ""}/${m[2] ?? ""}/${m[1] ?? ""}`;
};

/**
 * Pencatatan kehadiran peserta dari laporan klinik pelaksana yang belum terintegrasi (US-1912, KEPUTUSAN-1788) untuk
 * Layanan Pelanggan. Hanya perubahan yang dikirim; status dan konfirmasi identitas yang sama tidak ditulis ulang,
 * koreksi menjadi catatan baru di server. Kehadiran yang dikirim sistem klinik tampil dengan pencatatnya. Mulai hari
 * pelaksanaan saja (server `3291`), kecuali koreksi peserta yang sudah tercatat Hadir: sesudah jadwal diundur, barisnya
 * tetap dapat diubah sebelum hari jadwal baru (KEPUTUSAN-4032); peserta lain menunggu hari jadwal baru. Di masa itu
 * koreksi Hadir menjadi Tidak hadir tidak dapat dibatalkan sampai hari pelaksanaan (barisnya bukan lagi Hadir), jadi
 * akibatnya dikonfirmasi di panel sebaris sebelum dikirim (TD-2896). Ada tidaknya peserta Hadir dinilai dari hitungan
 * server untuk seluruh pesanan (`counts.attended`), bukan dari halaman yang sudah dimuat (TD-2897).
 *
 * Konfirmasi identitas di lokasi (US-1915 AC4, TD-2700, PT-66 centang eksplisit): kotak "Identitas dicocokkan" hanya
 * untuk pilihan Hadir dan tidak pernah tercentang otomatis untuk catatan Hadir baru; catatan Hadir yang sudah
 * dikonfirmasi tampil tercentang. Tidak hadir selalu dikirim `identity_confirmed: false` (server menolak sebaliknya,
 * `422` `requires_attended`). Hadir tanpa centang diterima server, tetapi hasil lab lengkap tidak dirilis ke akun peserta.
 */
export function KehadiranPesananKorporat({ klien, pesananId, onTersimpan }: KehadiranPesananKorporatProps) {
  const [daftar, setDaftar] = useState<DaftarKehadiran | null>(null);
  const [butir, setButir] = useState<readonly PesertaKehadiran[]>([]);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [draf, setDraf] = useState<Readonly<Record<string, DrafKehadiran>>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatSimpan, setGalatSimpan] = useState<Gagal | null>(null);
  /** Nama peserta yang centang identitasnya ditolak server (bukan Hadir lagi). */
  const [ditolak, setDitolak] = useState<readonly string[]>([]);
  const [info, setInfo] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [konfirmasi, setKonfirmasi] = useState(false);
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
    setDaftar(h.data);
    // Peserta yang dihapus di tengah penelusuran muncul lagi tanpa nama; yang lama dibuang (TD-2321).
    setButir((b) => gabungHalaman(b, h.data.items, (p) => p.participant_ref));
    setLanjut(h.data.has_more ? h.data.next_cursor : null);
  };

  /** Menulis draf satu baris; draf yang sama dengan catatan berlaku dibuang (bukan perubahan). */
  const ubahDraf = (p: PesertaKehadiran, baru: DrafKehadiran | null): void => {
    setInfo(null);
    setGalatSimpan(null);
    setDitolak([]);
    setKonfirmasi(false);
    setDraf((d) => {
      const lain = Object.fromEntries(Object.entries(d).filter(([ref]) => ref !== p.participant_ref));
      return baru === null || (baru.status === p.attendance_status && baru.identitas === p.identity_confirmed)
        ? lain
        : { ...lain, [p.participant_ref]: baru };
    });
  };

  const pilih = (p: PesertaKehadiran, nilai: string): void => {
    if (nilai !== "attended" && nilai !== "absent") {
      ubahDraf(p, null);
      return;
    }
    const kini = efektif(p, draf[p.participant_ref]);
    // Centang tidak pernah terbawa dari Tidak hadir atau belum dicatat: Hadir baru dimulai tanpa centang (PT-66).
    ubahDraf(p, { status: nilai, identitas: nilai === "attended" && kini.status === "attended" && kini.identitas });
  };

  const centang = (p: PesertaKehadiran, dicentang: boolean): void => {
    ubahDraf(p, { status: "attended", identitas: dicentang });
  };

  const perubahan: readonly CatatanKehadiran[] = Object.entries(draf).map(([participant_ref, d]) => ({
    participant_ref,
    status: d.status,
    identity_confirmed: d.status === "attended" && d.identitas,
  }));
  const namaPeserta = new Map(butir.map((p) => [p.participant_ref, p.full_name]));

  const simpan = async (): Promise<void> => {
    if (perubahan.length === 0 || sibuk) return;
    setSibuk(true);
    setGalatSimpan(null);
    setDitolak([]);
    let dicatat = 0;
    for (let i = 0; i < perubahan.length; i += MAKS_PER_KIRIM) {
      const kirim = perubahan.slice(i, i + MAKS_PER_KIRIM);
      const h = await klien.catatKehadiran(pesananId, kirim);
      if (!h.ok) {
        setSibuk(false);
        setKonfirmasi(false);
        const tolak = identitasDitolak(h, kirim, namaPeserta);
        if (tolak.length > 0) setDitolak(tolak);
        else setGalatSimpan(h);
        await muat();
        // Kelompok sebelumnya mungkin sudah tersimpan.
        if (dicatat > 0) onTersimpan?.();
        return;
      }
      dicatat += h.data.recorded_count;
    }
    setSibuk(false);
    setKonfirmasi(false);
    setDraf({});
    const tanpaIdentitas = perubahan.filter((c) => c.status === "attended" && !c.identity_confirmed).length;
    setInfo(
      `Kehadiran ${String(dicatat)} peserta tersimpan. HR melihat rekap terbaru di Web Korporat.` +
        (tanpaIdentitas === 0
          ? ""
          : ` ${String(tanpaIdentitas)} peserta Hadir belum ditandai identitasnya dicocokkan, jadi hasil lab lengkapnya belum dikirim ke akun peserta.`),
    );
    await muat();
    onTersimpan?.();
  };

  if (galat !== null && daftar === null) {
    return (
      <Alert variant="danger" title="Kehadiran gagal dimuat">
        <PesanGalat galat={galat} />
      </Alert>
    );
  }

  // Sebelum hari pelaksanaan jadwal berlaku hanya baris yang sudah tercatat Hadir yang dapat dikoreksi (server `3291`).
  const dapatDiubah = (p: PesertaKehadiran): boolean => daftar?.recordable === true || p.attendance_status === "attended";
  // Seluruh pesanan, bukan hanya halaman yang sudah dimuat (TD-2897).
  const adaHadir = (daftar?.counts.attended ?? 0) > 0;
  const hadirBelumDimuat = adaHadir && lanjut !== null && !butir.some((p) => p.attendance_status === "attended");
  // TD-2896: sebelum hari pelaksanaan setiap draf adalah koreksi peserta Hadir; yang menjadi Tidak hadir terkunci.
  const terkunci = daftar?.recordable === false ? perubahan.filter((c) => c.status === "absent").map((c) => c.participant_ref) : [];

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
          <p className="bo-sub">
            Centang Identitas dicocokkan hanya bila laporan klinik menyatakan identitas peserta sudah dicocokkan di lokasi layanan. Hasil lab lengkap baru
            dikirim ke akun peserta bila peserta Hadir dan identitasnya dicocokkan.
          </p>
          {daftar.recordable ? null : (
            <Alert variant="info" title="Belum hari pelaksanaan">
              {adaHadir
                ? `Kehadiran peserta lain dapat dicatat mulai hari pelaksanaan pesanan. Peserta yang sudah tercatat Hadir tetap dapat dikoreksi.${
                    hadirBelumDimuat ? " Pilih Tampilkan lebih banyak untuk menemukannya." : ""
                  }`
                : "Kehadiran dapat dicatat mulai hari pelaksanaan pesanan."}
            </Alert>
          )}
          {info === null ? null : (
            <Alert variant="success" title="Kehadiran tersimpan">
              {info}
            </Alert>
          )}
          {galatSimpan === null ? null : (
            <Alert variant="danger" title="Kehadiran tidak tersimpan">
              {galatSimpan.status === 422 ? "Isian kehadiran tidak diterima. Muat ulang halaman, periksa pilihan, lalu simpan lagi." : <PesanGalat galat={galatSimpan} />}
            </Alert>
          )}
          {ditolak.length === 0 ? null : (
            <Alert variant="danger" title="Kehadiran tidak tersimpan">
              {`Identitas dicocokkan hanya dapat dicentang untuk peserta Hadir: ${ditolak.join(", ")}. Kehadirannya mungkin baru dikoreksi dan daftar sudah dimuat ulang. Periksa pilihan lalu simpan lagi.`}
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
                  const e = efektif(p, draf[p.participant_ref]);
                  const nilai = e.status === "not_recorded" ? "" : e.status;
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
                        {p.attendance_status === "attended" ? (
                          <span className="bo-sub">{p.identity_confirmed ? "Identitas dicocokkan" : "Identitas belum dicocokkan"}</span>
                        ) : null}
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
                          disabled={!dapatDiubah(p) || sibuk}
                          onChange={(v) => {
                            pilih(p, v);
                          }}
                        />
                        {e.status === "attended" ? (
                          <Checkbox
                            className="bo-centang-identitas"
                            label="Identitas dicocokkan"
                            aria-label={`Identitas dicocokkan: ${p.full_name}`}
                            checked={e.identitas}
                            disabled={!dapatDiubah(p) || sibuk}
                            onChange={(ev) => {
                              centang(p, ev.target.checked);
                            }}
                          />
                        ) : null}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </DataTable>
          )}
          {konfirmasi && terkunci.length > 0 ? (
            <KonfirmasiAksi
              judul="Simpan sebagai Tidak hadir?"
              labelAksi="Simpan kehadiran"
              sibuk={sibuk}
              onBatal={() => {
                setKonfirmasi(false);
                pemicu.current?.focus();
              }}
              onKirim={() => void simpan()}
            >
              <p>
                {`${String(terkunci.length)} peserta diubah dari Hadir menjadi Tidak hadir. Hari pelaksanaan pesanan belum tiba, jadi perubahan ini tidak dapat dibatalkan sampai hari itu. Kehadirannya baru dapat diubah lagi mulai hari pelaksanaan, dan ringkasan hasilnya tidak dapat dicatat selama tidak tercatat Hadir.`}
              </p>
              <ul aria-label="Peserta yang menjadi Tidak hadir">
                {terkunci.map((ref) => (
                  <li key={ref}>{namaPeserta.get(ref) ?? "Peserta"}</li>
                ))}
              </ul>
              {perubahan.length > terkunci.length ? <p>{`${String(perubahan.length - terkunci.length)} perubahan lain ikut disimpan.`}</p> : null}
            </KonfirmasiAksi>
          ) : null}
          <div className="bo-aksi">
            {lanjut === null ? null : (
              <Button variant="text" loading={sibuk} onClick={() => void muatLagi()}>
                Tampilkan lebih banyak
              </Button>
            )}
            {daftar.recordable || adaHadir ? (
              <Button
                loading={sibuk}
                disabled={perubahan.length === 0}
                onClick={(e) => {
                  pemicu.current = e.currentTarget;
                  if (terkunci.length > 0) setKonfirmasi(true);
                  else void simpan();
                }}
              >
                {perubahan.length === 0 ? "Simpan kehadiran" : `Simpan kehadiran (${String(perubahan.length)})`}
              </Button>
            ) : null}
          </div>
        </>
      )}
    </section>
  );
}
