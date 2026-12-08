package app.omnichat.ui

import org.junit.Assert.assertEquals
import org.junit.Test

/** The phone numbers of the logins, typed the local way with the country picked beside them. */
class PhoneTest {
    @Test
    fun localNumbersGetThePickedCountry() {
        assertEquals("+41784214567", normalizePhone("078 421 45 67", "CH"))
        assertEquals("+41784214567", normalizePhone("78 421 45 67", "CH"))
        assertEquals("+33612345678", normalizePhone("06 12 34 56 78", "FR"))
        assertEquals("+390612345678", normalizePhone("06 1234 5678", "IT"))
        assertEquals("+393401234567", normalizePhone("340 123 4567", "IT"))
        assertEquals("+79123456789", normalizePhone("8 912 345 67 89", "RU"))
        assertEquals("+12125551234", normalizePhone("(212) 555-1234", "US"))
    }

    @Test
    fun internationalNumbersStayAsTyped() {
        assertEquals("+41784214567", normalizePhone("+41 78 421 45 67", "FR"))
        assertEquals("+41784214567", normalizePhone("0041 78 421 45 67", "FR"))
        // Already with the country code, without the +.
        assertEquals("+33612345678", normalizePhone("33 6 12 34 56 78", "FR"))
        assertEquals("+919876543210", normalizePhone("9876543210", "IN"))
    }
}
