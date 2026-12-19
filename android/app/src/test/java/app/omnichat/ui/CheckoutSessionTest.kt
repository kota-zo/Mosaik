package app.omnichat.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CheckoutSessionTest {
    @Test
    fun readsOnlyTheHostedSessionFromThePath() {
        assertEquals("cs_live_abc123", checkoutSession("https://checkout.stripe.com/c/pay/cs_live_abc123?locale=fr#value"))
        assertEquals("cs_test_abc123", checkoutSession("https://checkout.stripe.com/pay/cs_test_abc123"))
        assertNull(checkoutSession("https://checkout.stripe.com/pay?session=cs_live_abc123"))
        assertNull(checkoutSession("https://checkout.stripe.com/c/pay/cs_live_"))
        assertNull(checkoutSession("https://checkout.stripe.com/c/pay/cs_live_" + "a".repeat(196)))
    }

    @Test
    fun rejectsBrokenOrUnexpectedDestinations() {
        assertNull(checkoutSession(""))
        assertNull(checkoutSession("invalid url"))
        assertNull(checkoutSession("http://checkout.stripe.com/pay/cs_live_example"))
        assertNull(checkoutSession("https://checkout.stripe.com@example.org/pay/cs_live_example"))
        assertNull(checkoutSession("https://checkout.stripe.com.other.example/pay/cs_live_example"))
    }
}
