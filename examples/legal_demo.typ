#show table.where(stroke: none): it => block(breakable: false, it)
#let mdhtml-numbering(leaf: false, ..ns) = {
  let n = ns.pos()
  if n.len() == 1 { "" }
  else if n.len() == 2 { numbering("1", n.at(1)) + "." }
  else if n.len() == 3 { (if leaf { "" } else { numbering("1", n.at(1)) + "." }) + "(" + numbering("a", n.at(2)) + ")" }
  else if n.len() == 4 { (if leaf { "" } else { numbering("1", n.at(1)) + "." + "(" + numbering("a", n.at(2)) + ")" }) + "(" + numbering("i", n.at(3)) + ")" }
  else if n.len() == 5 { (if leaf { "" } else { numbering("1", n.at(1)) + "." + "(" + numbering("a", n.at(2)) + ")" + "(" + numbering("i", n.at(3)) + ")" }) + "(" + numbering("A", n.at(4)) + ")" }
  else if n.len() == 6 { (if leaf { "" } else { numbering("1", n.at(1)) + "." + "(" + numbering("a", n.at(2)) + ")" + "(" + numbering("i", n.at(3)) + ")" + "(" + numbering("A", n.at(4)) + ")" }) + "(" + numbering("I", n.at(5)) + ")" }
  else if n.len() == 7 { (if leaf { "" } else { numbering("1", n.at(1)) + "." + "(" + numbering("a", n.at(2)) + ")" + "(" + numbering("i", n.at(3)) + ")" + "(" + numbering("A", n.at(4)) + ")" + "(" + numbering("I", n.at(5)) + ")" }) + "(" + numbering("1", n.at(6)) + ")" }
}
#set heading(numbering: mdhtml-numbering)
#let mdhtml-heading-ref(target, prefix, leaf: false) = context {
  let number = mdhtml-numbering(leaf: leaf, ..counter(heading).at(target))
  link(target, prefix + number.trim(".", at: end, repeat: false))
}

= Offer of Employment <sec-offer>

`{{company_common_name}}` (the "Company") is pleased to offer `{{candidate_name}}` the position of `{{job_title}}`. This letter summarizes the key terms: #mdhtml-heading-ref(<sec-comp>, "Sections "), #mdhtml-heading-ref(<sec-equity>, "") and #mdhtml-heading-ref(<sec-atwill>, "").

== Compensation <sec-comp>

Your base salary will be `{{base_salary}}` per year, paid on `{{company_common_name}}`'s normal payroll schedule and subject to all withholdings required by law.#footnote[Including any deductions you authorize in writing.] <fn-1> Salary is reviewed annually as part of the process described in #link(<sec-offer>)[Offer of Employment].

== Equity <sec-equity>

`{{#equity.options}}`

Subject to approval by `{{company_common_name}}`'s Board of Directors, you will be granted an option to purchase `{{shares_subject_to_option}}` shares of `{{class_of_stock}}` at a strike price equal to fair market value on the date of grant. The option will vest over `{{vesting_schedule}}`.

Your option will be granted in tranches, `{{total_shares}}` shares in all:

#table(
  columns: (12fr, 8fr),
  table.header(table.cell(x: 0, y: 0)[#strong[Grant date]], table.cell(x: 1, y: 0)[#strong[Shares]]),
  table.cell(x: 0, y: 1, colspan: 2)[`{{#grants}}`],
  table.cell(x: 0, y: 2)[`{{date}}`],
  table.cell(x: 1, y: 2)[`{{shares}}`],
  table.cell(x: 0, y: 3, colspan: 2)[`{{/grants}}`],
)

`{{/equity.options}}`

`{{^equity.options}}`

This offer includes no stock option component.

`{{/equity.options}}`

`{{#equity.restricted_stock}}`

Subject to Board approval, you will be granted the right to purchase `{{number_shares}}` shares of `{{class_of_stock}}` under a Restricted Stock Purchase Agreement, vesting over `{{vesting_schedule}}`.

`{{/equity.restricted_stock}}`

Tax treatment is your responsibility; see also #mdhtml-heading-ref(<sec-comp>, "your cash compensation ").

== At-Will Employment <sec-atwill>

Your employment with `{{company_common_name}}` is at will: either you or the Company may end it at any time, with or without cause. Nothing in #mdhtml-heading-ref(<sec-comp>, "Section ") or #mdhtml-heading-ref(<sec-equity>, "Section ") changes that.

#line(length: 100%)

To accept, sign below by `{{offer_expiration_date}}`.

#table(
  columns: 2,
  stroke: none,
  table.cell(x: 0, y: 0)[#strong[`{{company_common_name}}`]],
  table.cell(x: 1, y: 0)[#strong[Accepted and agreed:]],
  table.cell(x: 0, y: 1)[\ \ \ ],
  table.cell(x: 1, y: 1)[\ \ \ ],
  table.cell(x: 0, y: 2)[Signature: \_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_],
  table.cell(x: 1, y: 2)[Signature: \_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_\_],
  table.cell(x: 0, y: 3)[`{{#manager}}`Name: `{{name}}` (`{{title}}`)`{{/manager}}`],
  table.cell(x: 1, y: 3)[Name: `{{candidate_name}}`],
  table.cell(x: 0, y: 4)[Date: `{{offer_date}}`],
  table.cell(x: 1, y: 4)[Date: `{{signature_date}}`],
)

Please retain a copy of this letter for your records; the terms in #mdhtml-heading-ref(<sec-comp>, "Sections "), #mdhtml-heading-ref(<sec-equity>, "") and #mdhtml-heading-ref(<sec-atwill>, "") are the entire agreement.
