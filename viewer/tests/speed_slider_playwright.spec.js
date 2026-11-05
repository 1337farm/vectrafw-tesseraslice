const { test, expect } = require('@playwright/test');

test.describe('Playback speed slider', () => {
  test('slider opens drop-up centered above button and closes on outside click', async ({ page }) => {
    // Assume viewer server is running on localhost:8081
    await page.goto('http://localhost:8081/viewer/');
    await page.waitForSelector('#btn-speed-toggle');
    const btn = page.locator('#btn-speed-toggle');
    const panel = page.locator('#speed-slider-panel');

    await expect(panel).toBeHidden();

    // Click button to open
    await btn.click();
    await expect(panel).toBeVisible();

    // Position check: panel bottom should be at button bottom
    const btnBox = await btn.boundingBox();
    const panelBox = await panel.boundingBox();
    // panel bottom ≈ button bottom
    expect(Math.abs((panelBox.y + panelBox.height) - btnBox.y - btnBox.height)).toBeLessThan(2);
    // panel horizontally centered
    const btnCenterX = btnBox.x + btnBox.width / 2;
    const panelCenterX = panelBox.x + panelBox.width / 2;
    expect(Math.abs(btnCenterX - panelCenterX)).toBeLessThan(2);

    // Change speed via slider
    const slider = page.locator('#speed-slider');
    await slider.evaluate(el => { el.value = '3.5'; el.dispatchEvent(new Event('input', { bubbles: true })); });
    await page.waitForTimeout(100);
    const speedText = await page.locator('#speed-value').textContent();
    expect(speedText).toContain('3.5');

    // Click outside
    await page.locator('body').click({ position: { x: 10, y: 10 } });
    await expect(panel).toBeHidden();
  });
});
