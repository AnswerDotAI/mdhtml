"Typeset the offer letter, keeping the two signatures and their details together."
from mdhtml import mdhtml2pdf
from mdhtml.mustache import mustache_code

def letter_pdf(doc, dest):
    return mdhtml2pdf(doc, dest, tmpl=mustache_code, number_headings='legal', table_styles={'sig-block': 'stroke: none'},
        prelude='#show table.where(stroke: none): it => block(breakable: false, it)')
