<#import "template.ftl" as layout>
<#import "rs-icons.ftl" as icon>
<#import "rs-kode.ftl" as kode>
<#-- Pendaftaran nomor WhatsApp (required action rs-wa-enroll, ADR-032 butir 6, 7.1, 7.3; A32-T5). Fungsional; tata
     letak final dan hitung mundur milik A32-T8. Langkah dari server (rsWaStep): password (mode pemulihan), confirm (nomor
     sudah terisi), input (nomor kosong atau diubah), code (kode dari WhatsApp), offer (tawaran kode pemulihan).
     Nomor tersimpan hanya tampil sebagai empat digit terakhir (rsWaHint, KEPUTUSAN-772); nomor yang diketik tidak
     dipantulkan kembali. Satu blok umpan balik: galat role=alert, info role=status.
     rsWaRv (factor-mode=reverse, ADR-037, TD-771): teks dan tombol langkah nomor tidak menjanjikan kode dikirim; tombol
     lanjut membuka halaman kirim login-rs-wa-kirim.ftl (tujuan enroll). Langkah code tidak pernah dirender di mode ini. -->
<@layout.registrationLayout displayMessage=false rsSplit=true; section>
<!-- template: login-rs-wa-enroll.ftl (ruang-sehat-korporat) -->
    <#assign rsLangkah = rsWaStep!"input">
    <#assign rsRv = rsWaRv!false>
    <#if section = "header">
        <#if rsLangkah == "offer">${msg("rsWaEnrollTawaranJudul")}<#else>${msg("rsWaEnrollJudul")}</#if>
    <#elseif section = "rsIntro">
        <p class="rs-panel-form__bantuan">
            <#if rsLangkah == "password">${msg("rsWaEnrollBantuanPassword")}
            <#elseif rsLangkah == "confirm" && rsWaHint??>${msg(rsRv?then("rsWaEnrollRvBantuanTerisi", "rsWaEnrollBantuanTerisi"), rsWaHint)}
            <#elseif rsLangkah == "code" && rsWaHint??>${msg("rsWaBantuan", rsWaHint)}
            <#elseif rsLangkah == "offer">${msg("rsWaEnrollTawaranBantuan")}
            <#else>${msg(rsRv?then("rsWaEnrollRvBantuanKosong", "rsWaEnrollBantuanKosong"))}</#if>
        </p>
    <#elseif section = "form">
        <#assign rsGalatIsian = messagesPerField.existsError('otp','phone','password')>
        <form id="kc-rs-wa-enroll-form" class="rs-form" action="${url.loginAction}" method="post" novalidate="novalidate" data-rs-wa-step="${rsLangkah}">
            <#if rsLangkah == "password">
                <div class="rs-kolom">
                    <label for="password" class="rs-label">${msg("rsLabelSandi")}</label>
                    <div class="rs-isian">
                        <span class="rs-isian__ikon"><@icon.material name="lock" /></span>
                        <input id="password" name="password" type="password" class="rs-input" autocomplete="current-password" required autofocus<#if rsGalatIsian || (message?has_content && message.type == 'error')> aria-describedby="kc-rs-wa-feedback"</#if>>
                    </div>
                </div>
            <#elseif rsLangkah == "input">
                <div class="rs-kolom">
                    <label for="phone" class="rs-label">${msg("rsWaEnrollLabelNomor")}</label>
                    <div class="rs-isian">
                        <input id="phone" name="phone" type="tel" class="rs-input rs-input--tanpa-ikon" autocomplete="tel" inputmode="tel" maxlength="20" placeholder="${msg("rsWaEnrollPlaceholderNomor")}" required autofocus<#if rsGalatIsian || (message?has_content && message.type == 'error')> aria-describedby="kc-rs-wa-feedback"</#if>>
                    </div>
                </div>
            <#elseif rsLangkah == "code">
                <div class="rs-kolom">
                    <label for="otp" class="rs-label">${msg("rsWaLabelKode")}</label>
                    <@kode.kotak galat=messagesPerField.existsError('otp') terhubung=(rsGalatIsian || (message?has_content && message.type == 'error')) />
                </div>
            </#if>

            <div id="kc-rs-wa-feedback">
                <#if rsGalatIsian>
                    <div id="kc-rs-wa-error" class="rs-umpan rs-umpan--galat" role="alert">
                        <p class="kc-feedback-text">${kcSanitize(messagesPerField.getFirstError('otp','phone','password'))?no_esc}</p>
                    </div>
                <#elseif message?has_content>
                    <div id="kc-rs-wa-${(message.type == 'error')?then('error', 'notice')}" class="rs-umpan rs-umpan--${message.type}" role="${(message.type == 'error')?then('alert', 'status')}">
                        <p class="kc-feedback-text">${kcSanitize(message.summary)?no_esc}</p>
                    </div>
                </#if>
            </div>

            <div class="rs-aksi">
                <#if rsLangkah == "password">
                    <button id="kc-rs-wa-lanjut" name="lanjut" value="1" type="submit" class="rs-tombol rs-tombol--utama"><span>${msg("rsWaEnrollTombolLanjut")}</span></button>
                <#elseif rsLangkah == "confirm">
                    <button id="kc-rs-wa-send" name="send" value="1" type="submit" class="rs-tombol rs-tombol--utama"><span>${msg(rsRv?then("rsWaEnrollRvTombolLanjut", "rsWaEnrollTombolKirim"))}</span></button>
                    <button id="kc-rs-wa-edit" name="edit" value="1" type="submit" formnovalidate class="rs-tombol rs-tombol--sekunder"><span>${msg("rsWaEnrollTombolUbah")}</span></button>
                <#elseif rsLangkah == "input">
                    <button id="kc-rs-wa-send" name="send" value="1" type="submit" class="rs-tombol rs-tombol--utama"><span>${msg(rsRv?then("rsWaEnrollRvTombolLanjut", "rsWaEnrollTombolKirim"))}</span></button>
                <#elseif rsLangkah == "code">
                    <button id="kc-rs-wa-verify" name="verify" value="1" type="submit" class="rs-tombol rs-tombol--utama"><span>${msg("rsWaEnrollTombolDaftar")}</span></button>
                    <button id="kc-rs-wa-resend" name="resend" value="1" type="submit" formnovalidate class="rs-tombol rs-tombol--sekunder"><span>${msg("rsWaTombolKirimUlang")}</span></button>
                    <button id="kc-rs-wa-edit" name="edit" value="1" type="submit" formnovalidate class="rs-tombol rs-tombol--sekunder"><span>${msg("rsWaEnrollTombolUbah")}</span></button>
                <#elseif rsLangkah == "offer">
                    <button id="kc-rs-wa-codes" name="recovery-codes" value="create" type="submit" class="rs-tombol rs-tombol--utama"><span>${msg("rsWaEnrollTombolBuatKode")}</span></button>
                    <#-- rsWaKodeWajib: mode kode pemulihan realm "required" (KEPUTUSAN-1341); server juga menolak "skip". -->
                    <#if !(rsWaKodeWajib!false)>
                        <button id="kc-rs-wa-skip" name="recovery-codes" value="skip" type="submit" class="rs-tombol rs-tombol--sekunder"><span>${msg("rsWaEnrollTombolLewati")}</span></button>
                    </#if>
                </#if>
            </div>
        </form>
    <#elseif section = "rsFooter">
        <div class="rs-kaki">
            <div class="rs-keamanan">
                <span class="rs-keamanan__ikon"><@icon.material name="shield_lock" size=18 /></span>
                <span>${msg("rsCatatanKeamanan")}</span>
            </div>
        </div>
    </#if>
</@layout.registrationLayout>
