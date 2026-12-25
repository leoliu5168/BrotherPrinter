package tw.swiftprint.device

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class FactsTest {
    private val pdf = "application/pdf"
    private val docx = "application/vnd.openxmlformats-officedocument.wordprocessingml.document"

    @Test
    fun namesStayAsTheyAre() {
        assertEquals("報告.pdf", safeName("報告.pdf", pdf))
        assertEquals("A.JPEG", safeName("A.JPEG", "image/jpeg"))
        assertEquals("data.bin", safeName("data.bin", "application/octet-stream"))
        assertEquals("a b (1).docx", safeName("a b (1).docx", docx))
    }

    @Test
    fun namesCannotLeaveTheirFolder() {
        assertEquals("passwd.pdf", safeName("../../etc/passwd", pdf))
        assertEquals("x.pdf", safeName("..\\..\\x.pdf", pdf))
        assertEquals("檔案.pdf", safeName("..", pdf))
        assertEquals("檔案.pdf", safeName("a/", pdf))
        assertEquals("檔案", safeName(null, null))
        assertEquals("a_b_.png", safeName("a\u0000b?.png", "image/png"))
        assertEquals("hidden.pdf", safeName(".hidden", pdf))
    }

    @Test
    fun endingsComeFromTheTypeWhenMissing() {
        assertEquals("IMG_1.jpg", safeName("IMG_1", "image/jpeg"))
        assertEquals("report.2026.pdf", safeName("report.2026", pdf))
        assertEquals("photo.jfif.jpg", safeName("photo.jfif", "image/jpeg"))
        assertEquals("note.txt", safeName("note", "text/plain; charset=utf-8"))
    }

    @Test
    fun longNamesFitAndKeepTheirEnding() {
        val name = safeName("印".repeat(300) + ".pdf", pdf)
        assertTrue(name.endsWith("印.pdf"))
        assertTrue(name.toByteArray().size <= 255)
        assertTrue(safeName("😀".repeat(300), pdf).endsWith("😀.pdf"))
        assertTrue(safeName("a." + "b".repeat(300), null).length <= 255)
    }

    @Test
    fun sharedTypes() {
        assertEquals(pdf, FileTypes.common(listOf(pdf, pdf)))
        assertEquals("image/*", FileTypes.common(listOf("image/png", "image/jpeg")))
        assertEquals("*/*", FileTypes.common(listOf("image/png", pdf)))
        assertEquals("image/jpeg", FileTypes.mime("JPG"))
        assertEquals("image/bmp", FileTypes.mime("bmp"))
    }

    @Test
    fun wifiFacts() {
        assertEquals("家裡 5G", WifiFacts.name("\"家裡 5G\""))
        assertEquals("\"", WifiFacts.name("\"\"\""))
        assertNull(WifiFacts.name("<unknown ssid>"))
        assertNull(WifiFacts.name("\"\""))
        assertEquals("c4fa", WifiFacts.name("c4fa"))
        assertEquals(100, WifiFacts.signal(-40))
        assertEquals(60, WifiFacts.signal(-70))
        assertNull(WifiFacts.signal(-127))
        assertEquals("2.4 GHz", WifiFacts.band(2437))
        assertEquals("5 GHz", WifiFacts.band(5180))
        assertEquals("6 GHz", WifiFacts.band(5955))
        assertNull(WifiFacts.band(-1))
    }
}
