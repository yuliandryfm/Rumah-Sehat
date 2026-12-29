"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, Dialog } from "@rs/ui";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import type { Gagal, HalamanRiwayat, Hasil } from "../../lib/keuangan-rekanan/klien.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { PesanGalat } from "../PesanGalat.tsx";

/** Satu baris riwayat berlaku-mulai yang sudah diberi label tampilan. */
export interface BarisJadwal {
  readonly id: string;
  readonly label: string;
  readonly mulai: string;
  readonly state: "scheduled" | "in_effect" | "superseded";
}

export interface RiwayatJadwalProps {
  /** Kata benda untuk teks: "margin" atau "biaya rekanan". */
  readonly benda: string;
  readonly judulRiwayat: string;
  readonly kosong: string;
  /** Halaman riwayat dari API (cursor `null` = halaman pertama), sudah dipetakan ke {@link BarisJadwal}. */
  readonly muatHalaman: (cursor: string | null) => Promise<Hasil<HalamanRiwayat<BarisJadwal>>>;
  /** Pembatalan baris mendatang; `null` = pengguna tidak boleh membatalkan (bukan Keuangan). */
  readonly batalkan: ((id: string, alasan: string) => Promise<Hasil<unknown>>) | null;
  /** Berubah setiap kali data rekanan dimuat ulang (setelah simpan atau batal): riwayat kembali ke halaman pertama. */
  readonly versi: number;
  /**
   * Dipanggil setelah percobaan pembatalan: pesan untuk banner halaman bila berhasil, `null` bila ditolak (data berubah).
   * Pemanggil memuat ulang data rekanan, sehingga {@link RiwayatJadwalProps.versi} naik dan riwayat dimuat ulang.
   */
  readonly onBerubah: (pesan: string | null) => void;
}

/** Penanda sama dengan riwayat lain di halaman ini (perjanjian, profil pajak): baris tergantikan hanya bertitik abu-abu. */
const STATUS: Record<BarisJadwal["state"], { readonly label: string | null; readonly tone: "info" | "success"; readonly kelas: string | null }> = {
  scheduled: { label: "Mendatang", tone: "info", kelas: "bo-riwayat--tunggu" },
  in_effect: { label: "Berlaku sekarang", tone: "success", kelas: null },
  superseded: { label: null, tone: "info", kelas: "bo-riwayat--batal" },
};

/**
 * Riwayat berlaku-mulai berpaginasi cursor (TD-655) dengan pembatalan baris terjadwal (TD-674). Terbaru dulu; "Tampilkan
 * riwayat lebih lama" memuat halaman berikutnya. Tombol "Batalkan jadwal" hanya pada baris yang belum berlaku dan hanya
 * untuk Keuangan; konfirmasi lewat dialog dengan alasan wajib. Kedudukan akhir ditentukan API (jam database): baris yang
 * keburu berlaku ditolak 3005 dan riwayat dimuat ulang.
 */
export function RiwayatJadwal({ benda, judulRiwayat, kosong, muatHalaman, batalkan, versi, onBerubah }: RiwayatJadwalProps) {
  const idJudul = useId();
  const [baris, setBaris] = useState<readonly BarisJadwal[] | null>(null);
  const [cursor, setCursor] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibukLanjut, setSibukLanjut] = useState(false);
  const [target, setTarget] = useState<BarisJadwal | null>(null);
  const [galatBatal, setGalatBatal] = useState<Gagal | null>(null);
  const permintaan = useRef(0);

  const muatAwal = useCallback(async () => {
    const ke = ++permintaan.current;
    const h = await muatHalaman(null);
    if (ke !== permintaan.current) return;
    if (h.ok) {
      setBaris(h.data.items);
      setCursor(h.data.hasMore ? h.data.nextCursor : null);
      setGalat(null);
    } else setGalat(h);
  }, [muatHalaman]);

  useEffect(() => {
    void muatAwal();
  }, [muatAwal, versi]);

  const lanjut = async () => {
    if (cursor === null || sibukLanjut) return;
    setSibukLanjut(true);
    const ke = permintaan.current;
    const h = await muatHalaman(cursor);
    setSibukLanjut(false);
    if (ke !== permintaan.current) return;
    if (h.ok) {
      setBaris((b) => [...(b ?? []), ...h.data.items]);
      setCursor(h.data.hasMore ? h.data.nextCursor : null);
      setGalat(null);
    } else setGalat(h);
  };

  return (
    <div className="bo-riwayat-jadwal" aria-labelledby={idJudul} role="group">
      <h3 id={idJudul} className="bo-riwayat-jadwal__judul">
        {judulRiwayat}
      </h3>
      {galatBatal === null ? null : (
        <Alert variant="warning" title="Jadwal belum dibatalkan">
          {galatBatal.kode === RC.konflikStatus
            ? `Jadwal ${benda} ini sudah mulai berlaku atau sudah dibatalkan orang lain. Riwayat sudah dimuat ulang.`
            : <PesanGalat galat={galatBatal} />}
        </Alert>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Riwayat gagal dimuat">
          <PesanGalat galat={galat} />{" "}
          <Button variant="text" onClick={() => void (baris === null ? muatAwal() : lanjut())}>
            Coba lagi
          </Button>
        </Alert>
      )}
      {baris === null ? (
        galat === null ? <p className="bo-sub" role="status">Memuat riwayat...</p> : null
      ) : baris.length === 0 ? (
        <p className="bo-sub">{kosong}</p>
      ) : (
        <ul className="bo-riwayat">
          {baris.map((b) => {
            const s = STATUS[b.state];
            const terjadwal = b.state === "scheduled";
            return (
              <li key={b.id} {...(s.kelas === null ? {} : { className: s.kelas })}>
                <div className="bo-riwayat-jadwal__baris">
                  <div>
                    <strong>{b.label}</strong> {s.label === null ? null : <Badge tone={s.tone}>{s.label}</Badge>}
                    <span className="bo-sub">
                      {terjadwal ? "Mulai" : "Sejak"} {formatWib(b.mulai)}
                    </span>
                  </div>
                  {terjadwal && batalkan !== null ? (
                    <Button
                      variant="text"
                      aria-label={`Batalkan jadwal ${benda} ${b.label} mulai ${formatWib(b.mulai)}`}
                      onClick={() => {
                        setGalatBatal(null);
                        setTarget(b);
                      }}
                    >
                      Batalkan jadwal
                    </Button>
                  ) : null}
                </div>
              </li>
            );
          })}
        </ul>
      )}
      {cursor === null ? null : (
        <div className="bo-tombol-baris">
          <Button variant="secondary" loading={sibukLanjut} loadingLabel="Memuat..." onClick={() => void lanjut()}>
            Tampilkan riwayat lebih lama
          </Button>
        </div>
      )}
      {target === null || batalkan === null ? null : (
        <DialogBatalJadwal
          benda={benda}
          baris={target}
          batalkan={batalkan}
          onTutup={() => {
            setTarget(null);
          }}
          onSelesai={(h) => {
            setTarget(null);
            if (h.ok) {
              onBerubah(`Jadwal ${benda} ${target.label} mulai ${formatWib(target.mulai)} dibatalkan.`);
              return;
            }
            setGalatBatal(h);
            onBerubah(null);
          }}
        />
      )}
    </div>
  );
}

/** Dialog konfirmasi pembatalan jadwal dengan alasan wajib (1-500 karakter, `delete_reason`, ADR-003). */
function DialogBatalJadwal({
  benda,
  baris,
  batalkan,
  onTutup,
  onSelesai,
}: {
  readonly benda: string;
  readonly baris: BarisJadwal;
  readonly batalkan: (id: string, alasan: string) => Promise<Hasil<unknown>>;
  readonly onTutup: () => void;
  readonly onSelesai: (h: Hasil<unknown>) => void;
}) {
  const id = useId();
  const ref = useRef<HTMLTextAreaElement>(null);
  const [alasan, setAlasan] = useState("");
  const [gi, setGi] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const kirim = async () => {
    if (sibuk) return;
    const a = alasan.trim();
    if (a === "") {
      setGi("Tulis alasan pembatalan, misalnya \"salah tanggal mulai\".");
      ref.current?.focus();
      return;
    }
    setGi(null);
    setSibuk(true);
    const h = await batalkan(baris.id, a);
    setSibuk(false);
    // Galat isian (422) tetap di dialog; selain itu dialog ditutup dan riwayat dimuat ulang oleh pemanggil.
    // Pesan isian hanya dari `isian` server; 422 tanpa isian alasan = galat server utuh lewat `PesanGalat` (bo34).
    if (!h.ok && h.status === 422) {
      const isian = h.isian.find((e) => e.field === "reason")?.message;
      setGi(isian ?? null);
      setGalat(isian === undefined ? h : null);
      return;
    }
    if (!h.ok && h.status !== 409 && h.status !== 404) {
      setGalat(h);
      return;
    }
    onSelesai(h);
  };

  return (
    <Dialog
      open
      role="alertdialog"
      title={`Batalkan jadwal ${benda}?`}
      description={`${baris.label} yang dijadwalkan mulai ${formatWib(baris.mulai)} tidak akan berlaku. Pengaturan yang berlaku sekarang tetap dipakai. Pembatalan tercatat di jejak audit.`}
      onClose={onTutup}
      dismissible={!sibuk}
      initialFocusRef={ref}
      actions={
        <>
          <Button variant="secondary" onClick={onTutup} disabled={sibuk}>
            Kembali
          </Button>
          <Button variant="destructive" loading={sibuk} loadingLabel="Membatalkan..." onClick={() => void kirim()}>
            Batalkan jadwal
          </Button>
        </>
      }
    >
      {galat === null ? null : (
        <Alert variant="danger" title="Jadwal belum dibatalkan">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      <div className="rs-field">
        <label className="rs-field__label" htmlFor={`${id}-a`}>
          Alasan pembatalan (wajib)
        </label>
        <textarea
          id={`${id}-a`}
          ref={ref}
          className="rs-field__input bo-textarea"
          rows={3}
          maxLength={500}
          value={alasan}
          aria-invalid={gi === null ? undefined : true}
          aria-describedby={gi === null ? `${id}-h` : `${id}-h ${id}-e`}
          onChange={(e) => {
            setAlasan(e.target.value);
          }}
        />
        <p className="rs-field__hint" id={`${id}-h`}>
          Disimpan bersama jadwal yang dibatalkan. Paling banyak 500 karakter.
        </p>
        {gi === null ? null : (
          <p className="rs-field__error" id={`${id}-e`}>
            <span aria-hidden="true" className="rs-field__error-icon">
              !
            </span>
            <span>{gi}</span>
          </p>
        )}
      </div>
    </Dialog>
  );
}
