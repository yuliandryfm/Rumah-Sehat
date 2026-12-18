<#-- Turunan login-reset-password.ftl keycloak.v2 26.8.2 untuk tema ruang-sehat-pasien (tampilan Clean Care, desain owner
     2026-12-18). Perubahan hanya tata letak dan teks tombol: kalimat penjelasan pindah ke bawah judul sebelum isian
     (bawaan: di kaki kartu, dipisah garis), tombol kirim memakai teks "Kirim tautan" (kunci rsKirimTautan; kunci doSubmit
     tidak diubah karena dipakai halaman ubah password), dan "Kembali ke halaman masuk" berupa tautan teks. Formulir,
     isian username, dan tujuan tautan sama dengan bawaan. -->
<#import "template.ftl" as layout>
<#import "field.ftl" as field>
<#import "buttons.ftl" as buttons>
<@layout.registrationLayout displayMessage=!messagesPerField.existsError('username'); section>
<!-- template: login-reset-password.ftl (ruang-sehat-pasien) -->
    <#if section = "header">
        ${msg("emailForgotTitle")}
    <#elseif section = "form">
        <p id="kc-reset-password-instruction" class="rs-cc-pengantar"><#if realm.duplicateEmailsAllowed>${msg("emailInstructionUsername")}<#else>${msg("emailInstruction")}</#if></p>
        <form id="kc-reset-password-form" class="${properties.kcFormClass!}" action="${url.loginAction}" method="post">
            <#assign label>
                <#if !realm.loginWithEmailAllowed>${msg("username")}<#elseif !realm.registrationEmailAsUsername>${msg("usernameOrEmail")}<#else>${msg("email")}</#if>
            </#assign>
            <@field.input name="username" label=label value=auth.attemptedUsername!'' autofocus=true />

            <@buttons.actionGroup>
              <@buttons.button id="kc-form-buttons" label="rsKirimTautan"/>
            </@buttons.actionGroup>
        </form>
        <p class="rs-cc-tautan-pusat"><a id="kc-back-to-login" href="${url.loginUrl}">${msg("backToLogin")}</a></p>
    </#if>
</@layout.registrationLayout>
