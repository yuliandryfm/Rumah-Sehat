"use client";

import { Alert, Button, Checkbox, Dialog, StatTile, TextField } from "@rs/ui";
import { useCallback, useState } from "react";
import type { BarisTarifPpn, Gagal, KlienKeuanganRekanan } from "../../lib/keuangan-rekanan/klien.ts";
import { berlakuMulaiKeIso, persenMarginKeBp, teksPersen } from "../../lib/keuangan-rekanan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { RiwayatJadwal, type BarisJadwal } from "./RiwayatJadwal.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface TarifPpnProps {
  readonly api: KlienKeuanganRekanan;
  /** Tarif yang berlaku sekarang dari pengaturan pajak (`null` = belum diatur). */
  readonly berlaku: { readonly rate_bp: number; readonly effective_from: string } | null;
  /** Naik setiap kali pengaturan pajak dimuat ulang: riwayat kembali ke halaman pertama. */
  readonly versi: number;
  /** Pesan sukses untuk banner halaman (`null` = tidak ada pesan), lalu pemanggil memuat ulang pengaturan. */
  readonly onBerubah: (pesan: string | null) => void;
}

const jadwal = (t: BarisTarifPpn): BarisJadwal => ({ id: t.tax_rate_id, label: teksPersen(t.rate_bp), mulai: t.effective_from, state: t.state });

/**
 * Tarif PPN PB-21 (US-812 AC4, CR-013): tarif berlaku, riwayat berpaginasi dengan pembatalan jadwal, dan formulir tarif
 * baru (segera atau tanggal mendatang). Tarif 0% wajib dicentang konfirmasinya (TD-123 butir (8)); setiap penyimpanan
 * dikonfirmasi lewat dialog yang menyebut tarif dan waktu berlakunya karena tarif memengaruhi semua pesanan baru. Hanya
 * Keuangan (halaman ini sudah dibatasi API dan menu). Batas bisnis tarif belum ditetapkan (sisa PT-28); batas di sini
 * batas teknis 0-100%.
 */
export function TarifPpn({ api, berlaku, versi, onBerubah }: TarifPpnProps) {
  const muatHalaman = useCallback(
    async (cursor: string | null) => {
      const h = await api.riwayatTarifPpn(cursor);
      return h.ok ? { ok: true as const, data: { ...h.data, items: h.data.items.map(jadwal) } } : h;
    },
    [api],
  );
  return (
    <section className="bo-bagian" aria-labelledby="judul-tarif">
      <h2 id="judul-tarif">Tarif PPN</h2>
      <p className="bo-sub">Dipakai untuk menghitung PPN pesanan baru. Pesanan yang harganya sudah terkunci tetap memakai tarif saat dikunci.</p>
      <div className="bo-ringkas">
        {berlaku === null ? (
          <StatTile
            label="Tarif PPN berlaku"
            value={<span className="bo-nilai-warning">Belum diatur</span>}
            detail="Pesanan ditolak sampai tarif PPN berlaku diatur."
          />
        ) : (
          <StatTile label="Tarif PPN berlaku" value={teksPersen(berlaku.rate_bp)} detail={`Sejak ${formatWib(berlaku.effective_from)}`} />
        )}
      </div>
      <RiwayatJadwal
        benda="tarif PPN"
        judulRiwayat="Riwayat tarif PPN"
        kosong="Belum ada tarif PPN yang pernah diatur."
        muatHalaman={muatHalaman}
        batalkan={(id, alasan) => api.batalkanTarifPpn(id, alasan)}
        versi={versi}
        onBerubah={onBerubah}
      />
      <FormTarifPpn
        api={api}
        onSelesai={(t) => {
          onBerubah(t);
        }}
      />
    </section>
  );
}

interface Rencana {
  readonly bp: number;
  readonly iso: string | null;
}

function FormTarifPpn({ api, onSelesai }: { readonly api: KlienKeuanganRekanan; readonly onSelesai: (t: string) => void }) {
  const [nilai, setNilai] = useState("");
  const [mulai, setMulai] = useState("");
  const [nolDisetujui, setNolDisetujui] = useState(false);
  const [gNilai, setGNilai] = useState<string | undefined>(undefined);
  const [gMulai, setGMulai] = useState<string | undefined>(undefined);
  const [gNol, setGNol] = useState<string | undefined>(undefined);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [rencana, setRencana] = useState<Rencana | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const bp = persenMarginKeBp(nilai);
  const nol = bp === 0;

  const periksa = () => {
    const iso = berlakuMulaiKeIso(mulai);
    const gn = bp === null ? "Isi tarif 0 sampai 100, paling banyak dua angka di belakang koma." : undefined;
    const gm = iso === undefined ? "Tanggal mulai berlaku tidak valid." : undefined;
    const gz = nol && !nolDisetujui ? "Centang konfirmasi bila tarif PPN memang 0%." : undefined;
    setGNilai(gn);
    setGMulai(gm);
    setGNol(gz);
    setGalat(null);
    if (bp === null || iso === undefined || gz !== undefined) return;
    setRencana({ bp, iso });
  };

  const simpan = async (r: Rencana) => {
    if (sibuk) return;
    setSibuk(true);
    const h = await api.aturTarifPpn(r.bp, r.bp === 0 && nolDisetujui, r.iso);
    setSibuk(false);
    setRencana(null);
    if (!h.ok) {
      setGNilai(h.isian.find((e) => e.field === "rate_bp")?.message);
      setGMulai(h.isian.find((e) => e.field === "effective_from")?.message);
      setGNol(h.isian.find((e) => e.field === "confirm_zero_rate")?.message);
      setGalat(h);
      return;
    }
    setGalat(null);
    setNilai("");
    setMulai("");
    setNolDisetujui(false);
    onSelesai(
      r.iso === null
        ? `Tarif PPN ${teksPersen(r.bp)} berlaku sekarang untuk pesanan baru.`
        : `Tarif PPN ${teksPersen(r.bp)} tersimpan dan berlaku mulai ${formatWib(r.iso)}.`,
    );
  };

  return (
    <>
      <form
        className="bo-form bo-form-sempit"
        noValidate
        aria-label="Atur tarif PPN"
        onSubmit={(e) => {
          e.preventDefault();
          periksa();
        }}
      >
        <h3 className="bo-riwayat-jadwal__judul">Atur tarif PPN baru</h3>
        {galat === null ? null : (
          <Alert variant="danger" title="Tarif PPN belum tersimpan">
            <PesanGalat galat={galat} />
          </Alert>
        )}
        <div className="bo-grid-2">
          <TextField
            label="Tarif PPN (%)"
            inputMode="decimal"
            autoComplete="off"
            value={nilai}
            onChange={(e) => {
              setNilai(e.target.value);
              setGNilai(undefined);
              setGNol(undefined);
              setNolDisetujui(false);
            }}
            hint="Contoh 11 atau 12,5. Paling banyak dua angka di belakang koma."
            {...(gNilai === undefined ? {} : { error: gNilai })}
          />
          <TextField
            label="Berlaku mulai (opsional)"
            type="datetime-local"
            value={mulai}
            onChange={(e) => {
              setMulai(e.target.value);
              setGMulai(undefined);
            }}
            hint="Kosongkan untuk berlaku segera. Tanggal lampau tidak diterima. Waktu dalam WIB."
            {...(gMulai === undefined ? {} : { error: gMulai })}
          />
        </div>
        {nol ? (
          <Checkbox
            label="Saya memastikan tarif PPN memang 0% (berbeda dengan tarif belum diatur)."
            checked={nolDisetujui}
            onChange={(e) => {
              setNolDisetujui(e.target.checked);
              setGNol(undefined);
            }}
            {...(gNol === undefined ? {} : { error: gNol })}
          />
        ) : null}
        <div className="bo-tombol-baris">
          <Button type="submit" variant="secondary">
            Simpan tarif PPN
          </Button>
        </div>
      </form>
      {rencana === null ? null : (
        <Dialog
          open
          role="alertdialog"
          title={`Simpan tarif PPN ${teksPersen(rencana.bp)}?`}
          description={
            rencana.iso === null
              ? "Tarif ini langsung berlaku untuk semua pesanan baru. Pesanan yang harganya sudah terkunci tidak berubah. Perubahan tercatat di jejak audit."
              : `Tarif ini berlaku mulai ${formatWib(rencana.iso)}. Sampai saat itu tarif sekarang tetap dipakai. Jadwal masih dapat dibatalkan sebelum mulai berlaku.`
          }
          onClose={() => {
            setRencana(null);
          }}
          dismissible={!sibuk}
          actions={
            <>
              <Button
                variant="secondary"
                disabled={sibuk}
                onClick={() => {
                  setRencana(null);
                }}
              >
                Kembali
              </Button>
              <Button loading={sibuk} loadingLabel="Menyimpan..." onClick={() => void simpan(rencana)}>
                Simpan tarif
              </Button>
            </>
          }
        />
      )}
    </>
  );
}
