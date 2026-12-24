package org.simplelive.mobile

import org.junit.Assert.assertEquals
import org.junit.Test

class FullscreenDirectionTest {
    @Test fun automaticWaitsForVideoAndLeavesSquareAlone() {
        for (aspect in listOf(0f, -1f, Float.NaN, Float.POSITIVE_INFINITY, 1f)) {
            assertEquals(FullscreenDirection.AUTO, FullscreenDirection.AUTO.resolve(aspect))
        }
        assertEquals(FullscreenDirection.PORTRAIT, FullscreenDirection.AUTO.resolve(9f / 16))
        assertEquals(FullscreenDirection.LANDSCAPE, FullscreenDirection.AUTO.resolve(4f / 3))
    }

    @Test fun manualDirectionOverridesBothLoadingAndVideo() {
        for (aspect in listOf(0f, 1f, .6f, 1.6f)) {
            for (direction in listOf(FullscreenDirection.PORTRAIT, FullscreenDirection.LANDSCAPE)) {
                assertEquals(direction, direction.resolve(aspect))
            }
        }
    }
}
