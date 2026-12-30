import { test, expect } from "@playwright/test"

test("自动添加开关始终在查询框内右侧，查询按钮在框外最右侧", async ({
  page,
}) => {
  await page.goto("/")
  await page.getByRole("button", { name: "字典", exact: true }).click()
  const toolbar = page.getByRole("search", { name: "查询字典" })
  await expect(page.getByRole("combobox", { name: "字典分组" })).toHaveCount(0)
  await expect(page.getByRole("button", { name: "管理分组" })).toHaveCount(0)
  const field = toolbar.locator('[data-slot="input-group"]')
  const toggle = field.getByRole("switch", { name: "未收录时自动添加" })
  const label = field.getByText("自动添加", { exact: true })
  const hint = page.getByRole("tooltip", { name: "未收录时自动添加" })
  const search = field.getByRole("searchbox")
  const query = toolbar.getByRole("button", { name: "查询", exact: true })
  await expect(search).toBeEnabled()
  await search.focus()
  for (const control of [toggle, query]) {
    await page.keyboard.press("Tab")
    await expect(control).toBeFocused()
    if (control === toggle) await expect(hint).toBeVisible()
  }
  await expect(hint).toBeHidden()

  for (const width of [
    1280, 960, 704, 703, 600, 416, 415, 390, 352, 351, 320,
  ]) {
    await page.setViewportSize({ width, height: 800 })
    await expect(label).toBeVisible()
    await expect(field).not.toContainText("未收录时自动添加")
    const [bar, box, input, knob, submit] = await Promise.all([
      toolbar.boundingBox(),
      field.boundingBox(),
      search.boundingBox(),
      toggle.boundingBox(),
      query.boundingBox(),
    ])
    expect(box).toMatchObject({ x: bar.x, y: bar.y, height: 36 })
    expect(knob).toMatchObject({ width: 28, height: 16 })
    expect(input.width).toBeGreaterThanOrEqual(100)
    expect(input.x + input.width).toBeLessThan(knob.x)
    expect(knob.y + knob.height / 2).toBe(box.y + box.height / 2)
    const inset = box.x + box.width - knob.x - knob.width
    expect(inset).toBeGreaterThan(0)
    expect(inset).toBeLessThanOrEqual(14)
    expect(submit).toMatchObject({ y: box.y, height: box.height })
    expect(submit.x - box.x - box.width).toBeCloseTo(8)
    expect(submit.x + submit.width).toBeCloseTo(bar.x + bar.width)
    expect(
      await toolbar.evaluate(
        (element) => element.scrollWidth <= element.clientWidth
      )
    ).toBe(true)
    if (width === 1280 || width === 320) {
      for (const trigger of [label, toggle]) {
        await trigger.hover()
        await expect(hint).toBeInViewport({ ratio: 1 })
        await search.hover()
        await expect(hint).toBeHidden()
        await expect(toggle).not.toBeChecked()
      }
    }
  }

  const draft = "很长的查询内容".repeat(40)
  await search.fill(draft)
  await label.click()
  await expect(toggle).toBeChecked()
  await expect(search).toHaveValue(draft)
  await search.press("Escape")
  await expect(search).toHaveValue("")
  await expect(toggle).toBeChecked()
  await expect(page.getByText("字典还是空的")).toBeVisible()
})

for (const width of [1280, 390, 320]) {
  test(`字典：添加、搜索、复制与行选择互不干扰（${width}px）`, async ({
    page,
    context,
  }) => {
    await page.setViewportSize({ width, height: 844 })
    await context.grantPermissions(["clipboard-read", "clipboard-write"])
    await page.goto("/")
    await page.getByRole("button", { name: "字典", exact: true }).click()
    await expect(page.getByText(/解压时自动尝试这些候选密码。/)).toBeVisible()
    await expect(page.getByText("字典还是空的")).toBeVisible()
    const query = await page
      .getByRole("button", { name: "查询", exact: true })
      .boundingBox()
    await page.getByRole("button", { name: "添加密码", exact: true }).click()
    const sheet = page.getByRole("dialog")
    const notifications = page.locator("[data-sonner-toaster]")
    const addFeedback = sheet.getByRole("status")
    const candidate = "long-password-".repeat(12) + "独特后缀"
    await sheet.getByLabel("新增单条", { exact: true }).fill(candidate)
    await sheet.getByRole("button", { name: "添加", exact: true }).click()
    await expect(addFeedback).toContainText("新增 1")
    await sheet.getByLabel("新增单条", { exact: true }).fill(candidate)
    await sheet.getByRole("button", { name: "添加", exact: true }).click()
    await expect(addFeedback).toContainText("重复 1")
    await expect(addFeedback).toBeInViewport()
    await sheet
      .getByLabel("粘贴多行", { exact: true })
      .fill(`${candidate}\nsecond-password`)
    await sheet.getByRole("button", { name: "添加多行", exact: true }).click()
    await expect(addFeedback).toContainText("新增 1")
    await expect(addFeedback).toContainText("重复 1")
    await page.screenshot({
      path: test.info().outputPath("dictionary-add.png"),
      animations: "disabled",
    })
    await sheet.getByRole("button", { name: "关闭", exact: true }).click()
    const search = page.getByRole("searchbox", { name: "搜索字典候选" })
    await search.fill("no-such-candidate")
    await search.press("Enter")
    await expect(
      page.getByText("没有匹配的候选", { exact: true })
    ).toBeVisible()
    await page.getByRole("button", { name: "显示全部候选" }).click()
    await expect(search).toHaveValue("")
    const copy = page.getByRole("button", {
      name: "复制候选 #1 的完整密码",
      exact: true,
    })
    const checkbox = page.getByRole("checkbox", {
      name: "选择候选 #1",
      exact: true,
    })
    const row = page.getByRole("row").filter({ has: copy })
    await copy.focus()
    await page.keyboard.press("Enter")
    await expect(copy.locator('[aria-label="已复制"]')).toBeVisible()
    await expect(
      notifications.getByText("密码已复制", { exact: true })
    ).toBeVisible()
    await expect(sheet).toHaveCount(0)
    await expect(checkbox).not.toBeChecked()
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
      candidate
    )
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth
      )
    ).toBe(true)
    const rowBeforeSelection = await row.boundingBox()
    const tableBeforeSelection = await page.getByRole("table").boundingBox()
    await row.getByRole("cell").last().click()
    await expect(checkbox).toBeChecked()
    await expect(
      page.getByRole("group", { name: "所选候选操作" })
    ).toBeVisible()
    await expect(
      page.getByRole("switch", { name: "未收录时自动添加" })
    ).toHaveCount(0)
    expect(
      await page.getByRole("button", { name: "删除所选" }).boundingBox()
    ).toMatchObject({ y: query.y, height: query.height })
    expect(await row.boundingBox()).toEqual(rowBeforeSelection)
    expect(await page.getByRole("table").boundingBox()).toEqual(
      tableBeforeSelection
    )
    await page.screenshot({
      path: test.info().outputPath("dictionary-selected.png"),
      animations: "disabled",
    })
    await page.getByRole("button", { name: "取消选择", exact: true }).click()
    await expect(checkbox).not.toBeChecked()
    await expect(search).toBeVisible()
    await expect(
      page.getByRole("switch", { name: "未收录时自动添加" })
    ).toBeVisible()
    expect(await row.boundingBox()).toEqual(rowBeforeSelection)
    await row.getByRole("cell").last().click()
    await copy.click()
    await expect(checkbox).toBeChecked()
    await checkbox.click()
    await expect(checkbox).not.toBeChecked()
    await row.getByRole("cell").last().click()
    await expect(checkbox).toBeChecked()
    await row.getByRole("cell").last().click()
    await expect(checkbox).not.toBeChecked()
    await checkbox.focus()
    await page.keyboard.press("Space")
    await expect(checkbox).toBeChecked()
    await page.keyboard.press("Space")
    await expect(checkbox).not.toBeChecked()
    await page.screenshot({
      path: test.info().outputPath("dictionary-list.png"),
      animations: "disabled",
    })
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth
      )
    ).toBe(true)

    await page.getByRole("button", { name: "添加密码", exact: true }).click()
    await sheet
      .getByLabel("粘贴多行", { exact: true })
      .fill(
        Array.from(
          { length: 40 },
          (_, index) => `scroll-candidate-${index}`
        ).join("\n")
      )
    await sheet.getByRole("button", { name: "添加多行", exact: true }).click()
    await expect(addFeedback).toContainText("新增 40")
    await sheet.getByRole("button", { name: "关闭", exact: true }).click()
    const viewport = page.locator(
      '.table-scroll-fade [data-slot="scroll-area-viewport"]'
    )
    const header = page.locator('.table-scroll-fade [data-slot="table-header"]')
    const headerBefore = await header.boundingBox()
    await expect
      .poll(() =>
        header.evaluate(
          (element) => getComputedStyle(element, "::after").opacity
        )
      )
      .toBe("0")
    const sizeSelect = page.getByRole("combobox", { name: "每页条数" })
    await sizeSelect.click()
    await page.getByRole("option", { name: "自定义", exact: true }).click()
    const customSize = page.getByRole("spinbutton", { name: "自定义每页条数" })
    await customSize.fill("10")
    await page.getByRole("button", { name: "应用", exact: true }).click()
    await expect(
      page.getByText("第 1 / 5 页 · 共 42 条", { exact: true })
    ).toBeVisible()
    await expect(page.getByRole("row")).toHaveCount(11)
    const jump = page.getByRole("spinbutton", { name: "跳转页码" })
    await jump.fill("5")
    await jump.press("Enter")
    await expect(
      page.getByText("第 5 / 5 页 · 共 42 条", { exact: true })
    ).toBeVisible()
    await expect(page.getByRole("row")).toHaveCount(3)
    await expect(page.getByText(/页加载完成/)).toHaveCount(0)
    await expect(
      page.getByRole("button", { name: "下一页", exact: true })
    ).toBeDisabled()
    await jump.fill("6")
    await expect(jump).toHaveValue("5")
    await jump.press("Enter")
    await expect(
      page.getByText("第 5 / 5 页 · 共 42 条", { exact: true })
    ).toBeVisible()
    await jump.fill("0")
    await expect(jump).toHaveValue("1")
    await jump.fill("-2")
    await expect(jump).toHaveValue("1")
    await jump.fill("9999")
    await expect(jump).toHaveValue("5")
    await jump.fill("")
    await expect(jump).toHaveValue("")
    await jump.fill("2")
    await page.getByRole("heading", { level: 1 }).click()
    await expect(jump).toHaveValue("2")
    await expect(page.getByLabel("共 5 页", { exact: true })).toHaveText("/ 5")
    await expect(
      page.getByText("第 2 / 5 页 · 共 42 条", { exact: true })
    ).toBeVisible()
    await jump.fill("")
    await page.getByRole("heading", { level: 1 }).click()
    await expect(jump).toHaveValue("2")
    await page.screenshot({
      path: test.info().outputPath("dictionary-pagination.png"),
      animations: "disabled",
    })
    await page.getByRole("button", { name: "首页", exact: true }).click()
    await expect(jump).toHaveValue("1")
    await page.getByRole("button", { name: "末页", exact: true }).click()
    await expect(jump).toHaveValue("5")
    await sizeSelect.click()
    await page.getByRole("option", { name: "自定义", exact: true }).click()
    await customSize.fill("20000")
    await customSize.press("Enter")
    await expect(sizeSelect).toContainText("20000 行/页")
    await expect(jump).toHaveValue("1")
    await expect(page.getByRole("row")).toHaveCount(43)
    for (const size of [50, 100, 500, 1000]) {
      await sizeSelect.click()
      await page
        .getByRole("option", { name: `${size} 行/页`, exact: true })
        .click()
      await expect(sizeSelect).toContainText(`${size} 行/页`)
      await expect(
        page.getByText("第 1 / 1 页 · 共 42 条", { exact: true })
      ).toBeVisible()
      await expect(page.getByRole("row")).toHaveCount(43)
    }
    await viewport.evaluate((element) => {
      element.scrollTop = 220
    })
    await expect
      .poll(() =>
        header.evaluate(
          (element) => getComputedStyle(element, "::after").opacity
        )
      )
      .toBe("1")
    const headerAfter = await header.boundingBox()
    expect(Math.abs(headerAfter.y - headerBefore.y)).toBeLessThan(1)
    expect(
      await viewport.evaluate((element) =>
        getComputedStyle(element)
          .getPropertyValue("--scroll-fade-t-size")
          .trim()
      )
    ).toBe("0px")
    const fadeTop = await header.evaluate((element) =>
      parseFloat(getComputedStyle(element, "::after").top)
    )
    expect(Math.abs(fadeTop - headerAfter.height)).toBeLessThan(1)
    await page.screenshot({
      path: test.info().outputPath("dictionary-scrolled.png"),
      animations: "disabled",
    })
    await viewport.evaluate((element) => {
      element.scrollTop = 0
    })
    await expect
      .poll(() =>
        header.evaluate(
          (element) => getComputedStyle(element, "::after").opacity
        )
      )
      .toBe("0")
  })
}

test("重新打开字典时分别恢复上次的开关选择，不恢复输入草稿", async ({
  page,
}) => {
  const open = async () => {
    await page.goto("/")
    await page.getByRole("button", { name: "字典", exact: true }).click()
  }
  const auto = page.getByRole("switch", { name: "未收录时自动添加" })
  const search = page.getByRole("searchbox", { name: "搜索字典候选" })
  const add = page.getByRole("button", { name: "添加密码", exact: true })
  const sheet = page.getByRole("dialog")
  const spaces = sheet.getByRole("switch", { name: "去除空格" })
  const single = sheet.getByLabel("新增单条", { exact: true })
  const pasted = sheet.getByLabel("粘贴多行", { exact: true })

  await open()
  await expect(auto).not.toBeChecked()
  await page.getByText("自动添加", { exact: true }).click()
  await expect(auto).toBeChecked()
  await search.fill("查询草稿")
  await add.click()
  await expect(spaces).not.toBeChecked()
  await single.fill("单条草稿")
  await pasted.fill("多行草稿")
  await spaces.click()
  await expect(spaces).toBeChecked()
  expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain(
    "草稿"
  )

  await open()
  await expect(auto).toBeChecked()
  await expect(search).toHaveValue("")
  await auto.press("Space")
  await expect(auto).not.toBeChecked()
  await add.click()
  await expect(spaces).toBeChecked()
  await expect(single).toHaveValue("")
  await expect(pasted).toHaveValue("")

  await open()
  await expect(auto).not.toBeChecked()
  await auto.click()
  await add.click()
  await expect(spaces).toBeChecked()
  await spaces.click()

  await open()
  await expect(auto).toBeChecked()
  await add.click()
  await expect(spaces).not.toBeChecked()
})

test("本机存储不可用时仍能切换，并提示设置保存失败", async ({ page }) => {
  await page.addInitScript(() => {
    for (const method of ["getItem", "setItem"]) {
      const original = Storage.prototype[method]
      Storage.prototype[method] = function (key, ...args) {
        if (key.startsWith("arc-recall:dictionary:")) {
          throw new DOMException("Storage unavailable", "SecurityError")
        }
        return original.call(this, key, ...args)
      }
    }
  })
  await page.goto("/")
  await page.getByRole("button", { name: "字典", exact: true }).click()
  const auto = page.getByRole("switch", { name: "未收录时自动添加" })
  await expect(auto).not.toBeChecked()
  await auto.click()
  await expect(auto).toBeChecked()
  await expect(page.getByText(/无法保存开关状态/)).toBeVisible()
  await page.getByRole("button", { name: "添加密码", exact: true }).click()
  const spaces = page.getByRole("switch", { name: "去除空格" })
  await spaces.click()
  await expect(spaces).toBeChecked()
})

test("查询仅在主动提交时添加缺失的完整密码，忽略空白与输入法确认", async ({
  page,
}) => {
  await page.goto("/")
  await page.getByRole("button", { name: "字典", exact: true }).click()
  const search = page.getByRole("searchbox", { name: "搜索字典候选" })
  const toggle = page.getByRole("switch", { name: "未收录时自动添加" })
  const query = page.getByRole("button", { name: "查询", exact: true })
  const rows = page.locator("[data-dictionary-index]")
  await expect(toggle).not.toBeChecked()
  await search.fill("资料 甲")
  await search.press("Enter")
  await expect(page.getByText("没有匹配的候选")).toBeVisible()
  await toggle.click()
  await page.getByRole("button", { name: "刷新", exact: true }).click()
  await expect(rows).toHaveCount(0)
  await search.dispatchEvent("keydown", { key: "Enter", isComposing: true })
  await expect(rows).toHaveCount(0)
  await query.click()
  await expect(rows).toHaveCount(1)
  await expect(rows.getByRole("button")).toHaveText("资料 甲")
  for (const [width, height] of [
    [320, 568],
    [600, 400],
  ]) {
    await page.setViewportSize({ width, height })
    await expect(rows.first()).toBeInViewport({ ratio: 1 })
    await expect(query).toBeInViewport({ ratio: 1 })
    await expect(toggle).toBeInViewport({ ratio: 1 })
  }
  await search.fill("资料")
  await search.press("Enter")
  await expect(rows).toHaveCount(2)
  await expect(page.getByText("已自动添加到字典。")).toBeVisible()
  await search.fill("资料 甲")
  await query.click()
  await expect(rows).toHaveCount(1)
  await expect(rows.getByRole("button")).toHaveText("资料 甲")
  expect(await page.getByText("该密码已在字典中。").count()).toBe(0)
  await search.fill("　 ")
  await query.click()
  await page.getByRole("button", { name: "清除搜索" }).click()
  await expect(rows).toHaveCount(2)
})

test("去除空格只影响提交的单条和多行文本，保留原稿及换行", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 650 })
  await page.goto("/")
  await page.getByRole("button", { name: "字典", exact: true }).click()
  await page.getByRole("button", { name: "添加密码", exact: true }).click()
  const sheet = page.getByRole("dialog")
  const single = sheet.getByLabel("新增单条", { exact: true })
  const pasted = sheet.getByLabel("粘贴多行", { exact: true })
  const toggle = sheet.getByRole("switch", { name: "去除空格" })
  const value = " 甲　乙 "
  await expect(toggle).not.toBeChecked()
  await single.fill(value)
  await single.press("Enter")
  await expect(sheet.getByRole("status")).toContainText("新增 1")
  await single.fill(value)
  await toggle.click()
  await expect(single).toHaveValue(value)
  await single.press("Enter")
  await expect(single).toHaveValue("")
  await single.fill("  　")
  await expect(
    sheet.getByRole("button", { name: "添加", exact: true })
  ).toBeDisabled()
  await pasted.fill(" 　\n　")
  const addLines = sheet.getByRole("button", { name: "添加多行" })
  await expect(addLines).toBeDisabled()
  await pasted.fill(" 甲 乙\n丙　丁\n　\n 戊 己 ")
  await addLines.click()
  await expect(sheet.getByRole("status")).toContainText(
    "新增 2 条，重复 1 条，无效 1 条"
  )
  await sheet.getByRole("button", { name: "关闭" }).click()
  const rows = page.locator("[data-dictionary-index]").getByRole("button")
  expect((await rows.allTextContents()).sort()).toEqual(
    [value, "甲乙", "丙丁", "戊己"].sort()
  )
})
