package app.omnichat.ui

import app.omnichat.Analytics
import app.omnichat.Analytics.CheckoutStep
import app.omnichat.BuildConfig
import app.omnichat.Prefs
import kotlinx.coroutines.CancellationException

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.animation.animateContentSize
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material.icons.filled.WorkspacePremium
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.repeatOnLifecycle
import app.omnichat.Premium
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.launch

/** Keep checkout IDs local. Only accept Stripe-hosted checkout links returned by our Worker. */
internal fun checkoutSession(url: String): String? {
    val uri = runCatching { java.net.URI(url) }.getOrNull() ?: return null
    if (uri.scheme != "https" || uri.rawAuthority != "checkout.stripe.com") return null
    val id = uri.rawPath.substringAfterLast('/')
    return id.takeIf { it.matches(Regex("cs_(?:test|live)_[A-Za-z0-9_]{1,195}")) }
}

/** A payment link opened from Stripe's page ("omnichat://premium?session=…"), waiting to be claimed. */
object PremiumReturn {
    val session = kotlinx.coroutines.flow.MutableStateFlow<String?>(null)
    /** A beta link's code (omnichat://premium?trial=…): the free trial dialog opens with it. */
    val trial = kotlinx.coroutines.flow.MutableStateFlow<String?>(null)
}

/**
 * Omnichat Premium: what it adds, the plans (paid on Stripe's page in the browser), a
 * licence key for another phone, and the state of this phone's licence.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PremiumScreen(repo: Repo, back: () -> Unit, openInvite: () -> Unit = {}) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val state by Premium.state.collectAsState()
    var busy by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var keyDialog by remember { mutableStateOf(false) }
    var forget by remember { mutableStateOf(false) }
    var trialCode by remember { mutableStateOf<String?>(null) }
    val pending by PremiumReturn.session.collectAsState()
    val betaLink by PremiumReturn.trial.collectAsState()
    LaunchedEffect(betaLink) { betaLink?.let { trialCode = it; PremiumReturn.trial.value = null } }
    LaunchedEffect(Unit) {
        app.omnichat.Analytics.paywallOpened(Upsell.focus.ifEmpty { "settings" })
        runCatching { repo.premiumRefresh() }
    }
    // A deep link and a resume can both finish the same claim. Only the first matching
    // result clears the pending checkout. A stale return must not erase a newer session.
    suspend fun claim(session: String, fromLink: Boolean) {
        try {
            repo.premiumClaim(session)
            if (Prefs.pendingCheckout(context)?.first == session) {
                Prefs.setPendingCheckout(context, null)
                Analytics.checkout(CheckoutStep.LICENCE_SAVED)
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            if (fromLink) error = e.shown
            if (Prefs.pendingCheckout(context)?.first == session) {
                // Background checks can happen before the user has paid. These are
                // unresolved attempts, not proof of a failed or abandoned payment.
                Analytics.checkout(if (fromLink) CheckoutStep.CLAIM_FAILED else CheckoutStep.RESUME_PENDING)
            }
        }
    }
    // Back in the app by any way after paying: claim the payment that was started here.
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(lifecycle) {
        lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.RESUMED) {
            val (s, at) = app.omnichat.Prefs.pendingCheckout(context) ?: return@repeatOnLifecycle
            if (System.currentTimeMillis() - at > 24 * 3600_000L) {
                Prefs.setPendingCheckout(context, null)
                Analytics.checkout(CheckoutStep.EXPIRED)
                return@repeatOnLifecycle
            }
            if (PremiumReturn.session.value == null && busy == null) {
                claim(s, fromLink = false)
            }
        }
    }
    // Back from the subscription page: the plan may have changed (or been cancelled).
    LaunchedEffect(lifecycle) {
        lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.RESUMED) {
            if (!app.omnichat.Prefs.pendingRefresh(context) || state.key.isEmpty()) return@repeatOnLifecycle
            app.omnichat.Prefs.setPendingRefresh(context, false)
            busy = tr("Updating your plan…")
            runCatching { repo.premiumActivate(state.key) }.onFailure { error = it.shown }
            busy = null
        }
    }
    // Back from Stripe's page: the payment becomes this phone's licence.
    LaunchedEffect(pending) {
        val s = pending ?: return@LaunchedEffect
        busy = tr("Unlocking premium…"); error = null
        claim(s, fromLink = true)
        PremiumReturn.session.value = null
        busy = null
    }
    var plans by remember { mutableStateOf<List<Premium.Plan>>(emptyList()) }
    var yearly by remember { mutableStateOf(false) }
    LaunchedEffect(state.plansUrl) { plans = Premium.plans() }
    fun buy(plan: String) {
        if (busy != null) return
        Analytics.checkout(CheckoutStep.STARTED, plan)
        busy = tr("Opening the payment page…"); error = null
        scope.launch {
            try {
                val url = repo.premiumCheckout(plan)
                val session = checkoutSession(url)
                if (session == null) {
                    Analytics.checkout(CheckoutStep.INVALID_URL, plan)
                    error = tr("It didn't work")
                    return@launch
                }
                if (app.omnichat.GitHubUpdater.enabled && session.startsWith("cs_test_")) {
                    Analytics.checkout(CheckoutStep.TEST_BLOCKED, plan)
                    error = tr("Paid plans open after the beta. Until then, Premium is free with your beta code.")
                    return@launch
                }
                Analytics.checkout(CheckoutStep.SESSION_READY, plan)
                try {
                    context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
                } catch (_: Exception) {
                    Analytics.checkout(CheckoutStep.LAUNCH_FAILED, plan)
                    error = tr("It didn't work")
                    return@launch
                }
                // Only replace an earlier pending checkout once Android accepts the new one.
                Prefs.setPendingCheckout(context, session)
                Analytics.checkout(CheckoutStep.LAUNCHED, plan)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Analytics.checkout(CheckoutStep.SESSION_FAILED, plan)
                error = e.shown ?: tr("It didn't work")
            } finally {
                busy = null
            }
        }
    }
    // Already subscribed: plan changes and the rest happen on Stripe's subscription page, which
    // shows what is charged and asks to confirm. Back here, the licence is read again.
    fun portal(plan: String = "") {
        busy = tr("Opening your subscription page…"); error = null
        scope.launch {
            runCatching { Premium.portal(state.key, plan) }
                .onSuccess { url ->
                    app.omnichat.Prefs.setPendingRefresh(context, true)
                    runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) }
                }
                .onFailure { error = it.shown }
            busy = null
        }
    }
    fun change(plan: String) = portal(plan)
    val period = if (yearly) "yearly" else "monthly"
    // What a year saves, from the prices Stripe has (not a fixed promise).
    val freeMonths = run {
        val m = plans.firstOrNull { it.id == "premium_monthly" }
        val y = plans.firstOrNull { it.id == "premium_yearly" }
        if (m != null && y != null && m.amount > 0 && m.currency.equals(y.currency, ignoreCase = true)) (12 - y.amount.toDouble() / m.amount).toInt() else 0
    }
    // The terms (with the seller's legal notice), readable from where a plan is bought.
    var terms by remember { mutableStateOf(false) }
    if (terms) {
        androidx.activity.compose.BackHandler { terms = false }
        LicenseText("Terms of use", "TERMS.txt", back = { terms = false })
        return
    }

    // What happens (an error, a trial or plan that starts) is shown at the top: go there.
    val listState = androidx.compose.foundation.lazy.rememberLazyListState()
    LaunchedEffect(error, state.plan) { if (error != null || state.active) listState.animateScrollToItem(0) }
    LargeTitlePage(title = tr("Plans"), back = back, grouped = false, listState = listState, horizontalPadding = 20.dp) { item(key = "plans") {
        Column(Modifier.fillMaxWidth()) {
            // A free trial from a beta code: Premium until its end, no subscription to manage.
            // The welcome Premium and the days earned by inviting friends: no subscription either.
            val gift = state.active && (state.plan.endsWith("_gift") || state.christmas)
            val trial = state.active && (state.plan.endsWith("_trial") || gift)
            val paying = state.subscription.isNotEmpty()
            val billedTier = state.subscription.substringBefore('_').let {
                if (it == "plus" || it == "privacy") it else "premium"
            }
            val referral by app.omnichat.Referral.state.collectAsState()
            if (state.dev || state.active) Text(
                when {
                    state.dev -> tr("Development build: everything is unlocked.")
                    state.christmas -> tr("Christmas gift · Extra Privacy until %1\$s. Your analytics setting stays the same.", dateOf(state.expires))
                    gift -> tr("Free Premium until %1\$s (welcome and invitations). Nothing is charged afterwards: it simply ends.",
                        dateOf(if (referral.until > 0) referral.until / 1000 else state.expires))
                    trial -> tr("Free trial of %1\$s until %2\$s. Nothing is charged afterwards: it simply ends.", planName(state.plan), dateOf(state.expires))
                    else -> tr("Active · %1\$s", planName(state.plan)) + if (state.expires > 0) " · " + tr("renews online before %1\$s", dateOf(state.expires)) else ""
                },
                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(top = 4.dp, bottom = 12.dp),
            )
            // Free trials are offered by a popup from the server (ServerPopups.kt); a beta code
            // can still be typed from "I have a licence key".
            error?.let { if (BuildConfig.VERSION_NAME.contains("-beta")) Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(bottom = 8.dp)) }
            // Inviting friends earns Premium days.
            if (referral.programme && !state.dev) Column(
                Modifier.fillMaxWidth().padding(bottom = 12.dp).clip(RoundedCornerShape(16.dp))
                    .background(MaterialTheme.colorScheme.surfaceVariant).clickable(onClick = openInvite).padding(14.dp),
            ) {
                Text(tr("Invite friends"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                Text(
                    tr("%1\$s days of Premium for you for each friend who uses Mosaik, %2\$s extra days for them.", referral.referrerDays, referral.inviteeDays),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 2.dp),
                )
            }
            // No free trial for a phone that already had a plan (active, ended or cancelled).
            // The welcome Premium is not a plan: the card trial stays offered after it.
            val hadPlan = (state.active && !gift) || state.dev || state.key.isNotEmpty()
            // Monthly or yearly, for both cards.
            Row(
                Modifier.padding(top = 8.dp).fillMaxWidth().clip(RoundedCornerShape(12.dp))
                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f)).padding(3.dp),
            ) {
                val yearLabel = when {
                    freeMonths >= 2 -> tr("Yearly · %1\$s months free", freeMonths)
                    freeMonths == 1 -> tr("Yearly · 1 month free")
                    else -> tr("Yearly")
                }
                listOf(false to tr("Monthly"), true to yearLabel).forEach { (y, label) ->
                    val pillBg by androidx.compose.animation.animateColorAsState(
                        if (yearly == y) MaterialTheme.colorScheme.surface else Color.Transparent,
                        androidx.compose.animation.core.tween(180),
                        label = "periodBg",
                    )
                    val pillText by androidx.compose.animation.animateColorAsState(
                        if (yearly == y) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                        androidx.compose.animation.core.tween(180),
                        label = "periodFg",
                    )
                    Box(
                        Modifier.weight(1f)
                            .clip(RoundedCornerShape(10.dp))
                            .background(pillBg)
                            .then(if (yearly == y) Modifier.border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(10.dp)) else Modifier)
                            .clickable { yearly = y }.padding(vertical = 9.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(label, color = pillText, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.labelLarge)
                    }
                }
            }
            Spacer(Modifier.height(12.dp))
            busy?.let {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(vertical = 8.dp)) {
                    CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                    Text(it, modifier = Modifier.padding(start = 12.dp))
                }
            }
            if (!BuildConfig.VERSION_NAME.contains("-beta")) error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(vertical = 8.dp)) }
            // Offline (or the licence server down): no prices; an active plan keeps working until its token ends.
            if (plans.isEmpty() && !state.dev && busy == null) Text(
                tr("The plans could not be loaded. Check your connection; a plan you have keeps working offline until its renewal date."),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(bottom = 8.dp),
            )
            TierCard(
                name = tr("Plus"), tagline = tr("For everyday chatting"),
                icon = Icons.Default.Bolt,
                plan = plans.firstOrNull { it.id == "plus_$period" }?.let { if (hadPlan) it.copy(trialDays = 0) else it },
                lines = listOf(
                    tr("3 accounts per network"),
                    tr("Hide read receipts and \"typing…\""),
                    tr("Scheduled messages and reminders"),
                    tr("Quick replies with a shortcut"),
                    tr("Follow-ups: who waits for you, who never answered"),
                ),
                current = paying && !state.dev && billedTier == "plus",
                action = when {
                    state.dev -> null
                    !paying -> ({ buy("plus_$period") })
                    billedTier != "plus" && state.subscription.endsWith(period) -> ({ change("plus_$period") })
                    else -> null
                },
                actionLabel = if (paying) tr("Switch to Plus") else null,
                busy = busy != null,
                // Opened from a Plus feature: that card stands out.
                highlight = Upsell.focus == "plus",
                recommended = Upsell.focus == "plus",
            )
            Spacer(Modifier.height(10.dp))
            TierCard(
                name = tr("Premium"), tagline = tr("For work and several accounts"),
                icon = Icons.Default.WorkspacePremium,
                plan = plans.firstOrNull { it.id == "premium_$period" }?.let { if (hadPlan) it.copy(trialDays = 0) else it },
                lines = listOf(
                    tr("Everything in Plus"),
                    tr("Unlimited accounts"),
                    tr("One message to a whole folder, with who answered"),
                    tr("Client cards, spreadsheet export and statistics"),
                    tr("Away message outside your working hours"),
                    tr("My audience: your Instagram followers, who came and who left"),
                    tr("Full ghost mode: not online, stories and view once unseen"),
                    tr("Contact activity: who started typing then stopped, online times"),
                    tr("See messages others deleted"),
                    tr("Save photos, videos and stories"),
                    tr("Voice messages to text, on your phone"),
                ),
                current = paying && !state.dev && billedTier == "premium",
                action = when {
                    state.dev -> null
                    !paying -> ({ buy("premium_$period") })
                    billedTier == "plus" -> ({ change("premium_$period") })
                    billedTier == "privacy" && state.subscription.endsWith(period) -> ({ change("premium_$period") })
                    else -> null
                },
                actionLabel = if (!paying) null else if (billedTier == "privacy") tr("Switch to Premium") else tr("Upgrade to Premium"),
                busy = busy != null,
                highlight = Upsell.focus != "plus" && Upsell.focus != "privacy",
                // Only named "Recommended" when opened from a feature this plan holds.
                recommended = Upsell.focus == "premium",
            )
            Spacer(Modifier.height(10.dp))
            val privacy = plans.firstOrNull { it.id == "privacy_$period" }
            TierCard(
                name = tr("Extra Privacy"), tagline = tr("Advanced privacy"),
                icon = Icons.Default.Shield,
                plan = privacy?.let { if (hadPlan) it.copy(trialDays = 0) else it },
                lines = listOf(
                    tr("Everything in Premium"),
                    tr("Links cleaned of their trackers, sent and opened"),
                    tr("Photos and videos sent without place, device or date"),
                    tr("No third-party pictures in link previews, no trackers on sign-in pages"),
                    tr("Chats locked one by one with your fingerprint"),
                    tr("Scheduled clean-up of what stays on the phone"),
                    tr("Private space"),
                ),
                current = paying && !state.dev && billedTier == "privacy",
                action = when {
                    // Offered once the licence server sells it.
                    state.dev || privacy == null -> null
                    !paying -> ({ buy("privacy_$period") })
                    billedTier != "privacy" -> ({ change("privacy_$period") })
                    else -> null
                },
                actionLabel = if (paying) tr("Upgrade to Extra Privacy") else null,
                busy = busy != null,
                highlight = Upsell.focus == "privacy",
                recommended = Upsell.focus == "privacy",
            )
            Spacer(Modifier.height(16.dp))
            Row(verticalAlignment = Alignment.Top, modifier = Modifier.padding(horizontal = 4.dp)) {
                Icon(Icons.Default.Lock, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 2.dp).size(15.dp))
                Text(
                    tr("Payment on Stripe's secure page. Cancel any time; your plan then lasts until the end of the period you paid for. A free trial ends by itself if you cancel before it ends."),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(start = 10.dp),
                )
            }
            TextButton(onClick = { terms = true }) { Text(tr("Terms of use")) }
            when {
                paying && !state.dev -> {
                    Spacer(Modifier.height(12.dp))
                    Column(
                        Modifier.fillMaxWidth()
                            .clip(RoundedCornerShape(16.dp))
                            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f))
                            .padding(14.dp),
                    ) {
                        AccentOutlinedButton(onClick = { portal() }, enabled = busy == null, modifier = Modifier.fillMaxWidth().height(48.dp)) {
                            Text(tr("Manage my subscription"), fontWeight = FontWeight.SemiBold)
                        }
                        Text(
                            tr("Change plan, cancel, update your card or get your invoices, on Stripe's secure page."),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(top = 8.dp),
                        )
                    }
                    Spacer(Modifier.height(10.dp))
                    LicenceKeyRow(state.key)
                    TextButton(onClick = { forget = true }) { Text(tr("Remove the plan from this phone"), color = MaterialTheme.colorScheme.error) }
                }
                state.dev -> {
                    Spacer(Modifier.height(12.dp))
                    Column(
                        Modifier.fillMaxWidth()
                            .clip(RoundedCornerShape(16.dp))
                            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f))
                            .padding(14.dp),
                    ) {
                        AccentOutlinedButton(onClick = {}, enabled = false, modifier = Modifier.fillMaxWidth().height(48.dp)) {
                            Text(tr("Manage my subscription"), fontWeight = FontWeight.SemiBold)
                        }
                        Text(
                            tr("On production licences, this button opens Stripe's secure portal to change plan, cancel anytime, update your card or get invoices."),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(top = 8.dp),
                        )
                    }
                }
                else -> {
                    TextButton(onClick = { keyDialog = true }) { Text(tr("I have a licence key")) }
                    if (!trial) TextButton(onClick = { trialCode = "" }) { Text(tr("I have a beta code")) }
                    if (state.reason.isNotEmpty() && state.key.isNotEmpty()) {
                        Text(tr(state.reason), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                    }
                }
            }
            Spacer(Modifier.height(24.dp))
        }
    } }
    if (keyDialog) {
        // A beta code typed here (shorter than a key) starts its free trial: people
        // mixed the two up and thought their beta code didn't work.
        fun isKey(key: String) = key.count { it.isLetterOrDigit() } == 20
        fun isBetaCode(key: String) = !isKey(key) && key.trim().length in 3..40 && key.trim().none { it == '-' || it.isWhitespace() }
        TextSheet(
            title = tr("Licence key"),
            message = tr("The key shown after your purchase. It works on up to 3 phones. A beta code works here too."),
            placeholder = "XXXXX-XXXXX-XXXXX-XXXXX",
            confirm = tr("Unlock"),
            valid = { isKey(it) || isBetaCode(it) },
            onConfirm = { key ->
                error = null
                if (isKey(key)) {
                    busy = tr("Unlocking premium…")
                    scope.launch { runCatching { repo.premiumActivate(key) }.onFailure { error = it.shown }; busy = null }
                } else {
                    busy = tr("Starting your free trial…")
                    scope.launch { runCatching { repo.premiumTrial(context, key.trim().uppercase()) }.onFailure { error = it.shown }; busy = null }
                }
            },
            onDismiss = { keyDialog = false },
        )
    }
    trialCode?.let { initial ->
        TextSheet(
            title = tr("Beta code"),
            initial = initial,
            message = tr("A code given to beta testers: Premium for free for a few days, without a card. One free trial per phone."),
            placeholder = "BETA",
            confirm = tr("Start the trial"),
            valid = { it.trim().length >= 3 },
            onConfirm = { code ->
                busy = tr("Starting your free trial…"); error = null
                scope.launch { runCatching { repo.premiumTrial(context, code.uppercase()) }.onFailure { error = it.shown }; busy = null }
            },
            onDismiss = { trialCode = null },
        )
    }
    if (forget) ConfirmSheet(
        title = tr("Remove premium from this phone?"),
        message = tr("Your licence stays valid: enter its key again to unlock premium here or on another phone."),
        confirm = tr("Remove"),
        onConfirm = { scope.launch { runCatching { repo.premiumForget() } } },
        onDismiss = { forget = false },
    )
}

@Composable
private fun LicenceKeyRow(key: String) {
    if (key.isEmpty()) return
    val clipboard = LocalClipboardManager.current
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(MaterialTheme.colorScheme.surfaceVariant).padding(16.dp)) {
        Text(tr("Your licence key"), style = MaterialTheme.typography.labelLarge)
        Text(key, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(vertical = 6.dp))
        Text(tr("Keep it: it unlocks premium on another phone or after a reinstall."), style = MaterialTheme.typography.bodySmall)
        TextButton(onClick = { clipboard.setText(AnnotatedString(key)) }) { Text(tr("Copy")) }
    }
}

/**
 * One offer, compact and plain: its mark and name, the real price for the chosen period (and what
 * an offer or a trial bills afterwards), its first three lines (the rest on demand), and the button.
 * One solid accent, no gradient or glow; the card that matches the feature opened only gets an outline.
 */
@Composable
private fun TierCard(
    name: String, tagline: String, icon: ImageVector, plan: Premium.Plan?, lines: List<String>,
    current: Boolean, action: (() -> Unit)?, actionLabel: String?, busy: Boolean,
    highlight: Boolean = false, recommended: Boolean = false,
) {
    val shape = RoundedCornerShape(16.dp)
    val accent = MaterialTheme.colorScheme.primary
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val short = 3
    var all by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxWidth().clip(shape)
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
            .border(1.dp, if (highlight || current) accent.copy(alpha = 0.6f) else MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f), shape)
            .animateContentSize()
            .padding(16.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(
                Modifier.size(36.dp).clip(RoundedCornerShape(10.dp)).background(accent.copy(alpha = 0.12f)),
                contentAlignment = Alignment.Center,
            ) { Icon(icon, contentDescription = null, tint = accent, modifier = Modifier.size(20.dp)) }
            Column(Modifier.weight(1f).padding(start = 12.dp)) {
                Text(name, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                Text(tagline, style = MaterialTheme.typography.bodySmall, color = muted)
            }
            val label = when {
                current -> tr("Your plan")
                recommended -> tr("Recommended")
                else -> null
            }
            if (label != null) Text(
                label, color = accent, style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(start = 8.dp).clip(RoundedCornerShape(6.dp)).background(accent.copy(alpha = 0.12f))
                    .padding(horizontal = 8.dp, vertical = 3.dp),
            )
        }
        // The price that is charged, for its period; with an offer, the usual one struck through beside it.
        val promo = plan != null && plan.hasPromo && !current
        if (plan != null) Row(verticalAlignment = Alignment.Bottom, modifier = Modifier.padding(top = 12.dp)) {
            Text(
                money(if (promo) plan.firstAmount else plan.amount, plan.currency),
                style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold,
            )
            if (promo) Text(
                money(plan.amount, plan.currency),
                style = MaterialTheme.typography.bodyMedium, color = muted,
                textDecoration = TextDecoration.LineThrough,
                modifier = Modifier.padding(start = 8.dp, bottom = 3.dp),
            )
            Text(
                " " + (if (plan.period == "yearly") tr("per year") else tr("per month")),
                style = MaterialTheme.typography.bodyMedium, color = muted,
                modifier = Modifier.padding(start = 2.dp, bottom = 3.dp),
            )
        }
        // The first month's offer (Christmas…): that month's price, then the usual one.
        if (promo) PromoBadge(plan!!, accent, Modifier.padding(top = 8.dp))
        Box(Modifier.padding(vertical = 12.dp).fillMaxWidth().height(1.dp).background(MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.35f)))
        val shown = if (all || lines.size <= short) lines else lines.take(short)
        shown.forEach { line ->
            Row(Modifier.padding(vertical = 3.dp), verticalAlignment = Alignment.Top) {
                Icon(Icons.Default.Check, contentDescription = null, tint = accent, modifier = Modifier.padding(top = 2.dp).size(16.dp))
                Text(line, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(start = 10.dp))
            }
        }
        if (lines.size > short) Text(
            if (all) tr("Show less") else tr("Show all") + " (${lines.size})",
            color = accent, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold,
            modifier = Modifier.padding(top = 2.dp).clip(RoundedCornerShape(8.dp)).clickable { all = !all }.padding(vertical = 6.dp, horizontal = 2.dp),
        )
        val trial = plan?.trialDays ?: 0
        if (!current && action != null) {
            Spacer(Modifier.height(12.dp))
            val label = actionLabel ?: if (trial > 0) tr("Try free for %1\$s days", trial) else tr("Choose %1\$s", name)
            if (highlight) Button(
                onClick = action, enabled = !busy,
                modifier = Modifier.fillMaxWidth().height(48.dp),
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(containerColor = accent),
            ) { Text(label, fontWeight = FontWeight.SemiBold) }
            else AccentOutlinedButton(onClick = action, enabled = !busy, modifier = Modifier.fillMaxWidth().height(48.dp)) {
                Text(label, fontWeight = FontWeight.SemiBold)
            }
        }
        // What a free trial bills once it ends, in full, right under its button.
        if (trial > 0 && !current && action != null && actionLabel == null) Text(
            if (plan != null && plan.hasPromo && plan.promoMonths > 1) tr("Then %1\$s a month for %2\$s months and %3\$s a month after. Cancel before the end and nothing is charged.", money(plan.firstAmount, plan.currency), plan.promoMonths, money(plan.amount, plan.currency))
            else if (plan != null && plan.hasPromo) tr("Then %1\$s the first month and %2\$s a month after. Cancel before the end and nothing is charged.", money(plan.firstAmount, plan.currency), money(plan.amount, plan.currency))
            else tr("Then %1\$s. Cancel before the end and nothing is charged.", plan?.let { money(it.amount, it.currency) + " " + (if (it.period == "yearly") tr("per year") else tr("per month")) }.orEmpty()),
            style = MaterialTheme.typography.bodySmall, color = muted,
            modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
        )
    }
}

/** The first month's offer of a plan: its name and reduction, then the price it gives (not its end). */
@Composable
fun PromoBadge(plan: Premium.Plan, accent: Color, modifier: Modifier = Modifier) {
    // The server's title in the app's language, else in English, else the app's own text.
    val name = plan.promoTitles[java.util.Locale.getDefault().language] ?: plan.promoTitles["en"]
        ?: if (plan.promo == "christmas") tr("Christmas offer") else tr("Special offer")
    val off = if (plan.promoPercent > 0) "-${plan.promoPercent} %" else "-" + money(plan.amount - plan.firstAmount, plan.currency)
    Column(modifier.fillMaxWidth()) {
        Text(
            "$name · $off", color = accent, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.labelMedium,
            modifier = Modifier.clip(RoundedCornerShape(6.dp)).background(accent.copy(alpha = 0.12f)).padding(horizontal = 8.dp, vertical = 3.dp),
        )
        Text(
            if (plan.promoMonths > 1) tr("%1\$s a month for the first %2\$s months, then %3\$s a month.", money(plan.firstAmount, plan.currency), plan.promoMonths, money(plan.amount, plan.currency))
            else tr("%1\$s the first month, then %2\$s a month.", money(plan.firstAmount, plan.currency), money(plan.amount, plan.currency)),
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp),
        )
    }
}

private fun money(cents: Long, currency: String): String = runCatching {
    val f = java.text.NumberFormat.getCurrencyInstance()
    f.currency = java.util.Currency.getInstance(currency.uppercase())
    f.format(cents / 100.0)
}.getOrDefault("%.2f %s".format(cents / 100.0, currency.uppercase()))

private fun planName(plan: String) = when (plan) {
    "plus_monthly" -> tr("Plus, monthly")
    "plus_yearly" -> tr("Plus, yearly")
    "premium_monthly", "monthly" -> tr("Premium, monthly")
    "premium_yearly", "yearly" -> tr("Premium, yearly")
    "privacy_monthly" -> tr("Extra Privacy, monthly")
    "privacy_yearly" -> tr("Extra Privacy, yearly")
    "lifetime", "premium_lifetime" -> "Premium" // not sold any more; one bought before stays valid
    "plus_trial" -> "Plus"
    "premium_trial", "premium_gift" -> "Premium"
    "privacy_trial" -> "Extra Privacy"
    else -> plan
}

private fun dateOf(unix: Long): String =
    java.text.DateFormat.getDateInstance(java.text.DateFormat.MEDIUM).format(java.util.Date(unix * 1000))
