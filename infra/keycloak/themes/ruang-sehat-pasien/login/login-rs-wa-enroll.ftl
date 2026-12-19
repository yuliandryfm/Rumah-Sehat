<#import "template.ftl" as layout>
<#-- Pendaftaran nomor WhatsApp realm pasien (required action rs-wa-enroll, ADR-032 butir 6, 7.1, 7.3; CR-048 B48-T3,
     tampilan minimal B48-T6). Langkah dari server (rsWaStep): password (mode pemulihan), confirm (nomor sudah terisi),
     input (nomor kosong atau diubah), code (kode dari WhatsApp), offer (tawaran kode pemulihan; rsWaKodeWajib = tanpa
     tombol lewati). ID, nama isian, dan data-rs-wa-step sama dengan tema ruang-sehat-korporat. Nomor tersimpan hanya
     empat digit terakhir (rsWaHint); nomor yang diketik tidak dipantulkan kembali. Teks DRAF (TD-452). Tampilan Clean
     Care (desain owner 2026-12-18): ikon galat sejajar baris pertama, catatan keamanan berikon perisai.
     rsWaRv (factor-mode=reverse, ADR-037, TD-771): teks dan tombol langkah nomor tidak menjanjikan kode dikirim; tombol
     lanjut membuka halaman kirim login-rs-wa-kirim.ftl (tujuan enroll). Langkah code tidak pernah dirender di mode ini. -->
<@layout.registrationLayout displayMessage=false; section>
<!-- template: login-rs-wa-enroll.ftl (ruang-sehat-pasien) -->
    <#assign rsLangkah = rsWaStep!"input">
    <#assign rsRv = rsWaRv!false>
    <#if section = "header">
        <#if rsLangkah == "offer">${msg("rsWaEnrollTawaranJudul")}<#else>${msg("rsWaEnrollJudul")}</#if>
    <#elseif section = "form">
        <#assign rsGalatIsian = messagesPerField.existsError('otp','phone','password')>
        <#assign rsDeskripsi = (rsGalatIsian || (message?has_content && message.type == 'error'))?then(' aria-describedby="kc-rs-wa-feedback"', '')>
        <p id="kc-rs-wa-bantuan">
            <#if rsLangkah == "password">${msg("rsWaEnrollBantuanPassword")}
            <#elseif rsLangkah == "confirm" && rsWaHint??>${msg(rsRv?then("rsWaEnrollRvBantuanTerisi", "rsWaEnrollBantuanTerisi"), rsWaHint)}
            <#elseif rsLangkah == "code" && rsWaHint??>${msg("rsWaBantuan", rsWaHint)}
            <#elseif rsLangkah == "offer"><#if rsWaKodeWajib!false>${msg("rsWaEnrollTawaranBantuanWajib")}<#else>${msg("rsWaEnrollTawaranBantuan")}</#if>
            <#else>${msg(rsRv?then("rsWaEnrollRvBantuanKosong", "rsWaEnrollBantuanKosong"))}</#if>
        </p>
        <form id="kc-rs-wa-enroll-form" class="${properties.kcFormClass!}" action="${url.loginAction}" method="post" novalidate="novalidate" data-rs-wa-step="${rsLangkah}">
            <#if rsLangkah == "password">
                <div class="${properties.kcFormGroupClass!}">
                    <label for="password" class="${properties.kcLabelClass!}">${msg("password")}</label>
                    <input id="password" name="password" type="password" class="${properties.kcInputClass!}" autocomplete="current-password" required autofocus${rsDeskripsi?no_esc}>
                </div>
            <#elseif rsLangkah == "input">
                <div class="${properties.kcFormGroupClass!}">
                    <label for="phone" class="${properties.kcLabelClass!}">${msg("rsWaEnrollLabelNomor")}</label>
                    <input id="phone" name="phone" type="tel" class="${properties.kcInputClass!}" autocomplete="tel" inputmode="tel" maxlength="20" placeholder="${msg("rsWaEnrollPlaceholderNomor")}" required autofocus${rsDeskripsi?no_esc}>
                </div>
            <#elseif rsLangkah == "code">
                <div class="${properties.kcFormGroupClass!}">
                    <label for="otp" class="${properties.kcLabelClass!}">${msg("rsWaLabelKode")}</label>
                    <input id="otp" name="otp" type="text" class="${properties.kcInputClass!}" autocomplete="one-time-code" inputmode="text" maxlength="6" autocapitalize="characters" spellcheck="false" required autofocus${rsDeskripsi?no_esc}>
                </div>
            </#if>

            <div id="kc-rs-wa-feedback">
                <#if rsGalatIsian>
                    <div id="kc-rs-wa-error" class="${properties.kcAlertClass!} pf-m-danger" role="alert">
                        <div class="${properties.kcAlertIconClass!}"><span class="${properties.kcFeedbackErrorIcon!}" aria-hidden="true"></span></div>
                        <p class="kc-feedback-text">${kcSanitize(messagesPerField.getFirstError('otp','phone','password'))?no_esc}</p>
                    </div>
                <#elseif message?has_content>
                    <div id="kc-rs-wa-${(message.type == 'error')?then('error', 'notice')}" class="${properties.kcAlertClass!} pf-m-${(message.type == 'error')?then('danger', 'info')}" role="${(message.type == 'error')?then('alert', 'status')}">
                        <div class="${properties.kcAlertIconClass!}"><span class="${(message.type == 'error')?then(properties.kcFeedbackErrorIcon!, properties.kcFeedbackInfoIcon!)}" aria-hidden="true"></span></div>
                        <p class="kc-feedback-text">${kcSanitize(message.summary)?no_esc}</p>
                    </div>
                </#if>
            </div>

            <div class="${properties.kcFormGroupClass!}">
                <#assign rsUtama = "${properties.kcButtonClass!} ${properties.kcButtonPrimaryClass!} ${properties.kcButtonBlockClass!}">
                <#assign rsSekunder = "${properties.kcButtonClass!} ${properties.kcButtonSecondaryClass!} ${properties.kcButtonBlockClass!}">
                <#if rsLangkah == "password">
                    <button id="kc-rs-wa-lanjut" name="lanjut" value="1" type="submit" class="${rsUtama}">${msg("rsWaEnrollTombolLanjut")}</button>
                <#elseif rsLangkah == "confirm">
                    <button id="kc-rs-wa-send" name="send" value="1" type="submit" class="${rsUtama}">${msg(rsRv?then("rsWaEnrollRvTombolLanjut", "rsWaEnrollTombolKirim"))}</button>
                    <button id="kc-rs-wa-edit" name="edit" value="1" type="submit" formnovalidate class="${rsSekunder}">${msg("rsWaEnrollTombolUbah")}</button>
                <#elseif rsLangkah == "input">
                    <button id="kc-rs-wa-send" name="send" value="1" type="submit" class="${rsUtama}">${msg(rsRv?then("rsWaEnrollRvTombolLanjut", "rsWaEnrollTombolKirim"))}</button>
                <#elseif rsLangkah == "code">
                    <button id="kc-rs-wa-verify" name="verify" value="1" type="submit" class="${rsUtama}">${msg("rsWaEnrollTombolDaftar")}</button>
                    <button id="kc-rs-wa-resend" name="resend" value="1" type="submit" formnovalidate class="${rsSekunder}">${msg("rsWaTombolKirimUlang")}</button>
                    <button id="kc-rs-wa-edit" name="edit" value="1" type="submit" formnovalidate class="${rsSekunder}">${msg("rsWaEnrollTombolUbah")}</button>
                <#elseif rsLangkah == "offer">
                    <button id="kc-rs-wa-codes" name="recovery-codes" value="create" type="submit" class="${rsUtama}">${msg("rsWaEnrollTombolBuatKode")}</button>
                    <#if !(rsWaKodeWajib!false)>
                        <button id="kc-rs-wa-skip" name="recovery-codes" value="skip" type="submit" class="${rsSekunder}">${msg("rsWaEnrollTombolLewati")}</button>
                    </#if>
                </#if>
            </div>
        </form>
        <div id="kc-cs-hint" class="${properties.kcFormGroupClass!}" role="note">
            <p class="rs-cc-catatan"><span class="fas fa-shield-alt rs-cc-catatan__ikon" aria-hidden="true"></span><span>${msg("rsWaJanganBagikan")}</span></p>
        </div>
    </#if>
</@layout.registrationLayout>
